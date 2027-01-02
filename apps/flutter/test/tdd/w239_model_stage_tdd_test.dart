// SPDX-License-Identifier: MIT

// Targeted TDD coverage for the still-uncovered lines of
// `lib/ui/model_stage.dart` (W239): every `ModelKind.fromWireName` alias,
// `wireName`, the `source: null` and unknown-source arms of
// `DisplayModel.problem`, `problemCode` on a healthy model,
// `ModelStageError.toString`, every `resolveDisplayModel` branch (early
// return, catalog failure, unknown catalog kind, missing asset value, file
// and url wins), the default backend-registry construction in `initState`,
// the non-`ModelStageError` snapshot error mapping, and the
// `_loadFailureMessage` branches. All through the production widget / pure
// functions with the shared in-memory fake; no sockets, no hardware.

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_runtime.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/features/stage/native_model_surface.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/ui/model_stage.dart';

import '../support/fakes.dart';

Map<String, dynamic> _card(Map<String, dynamic> airi) => <String, dynamic>{
  'spec': 'chara_card_v3',
  'data': <String, dynamic>{
    'name': 'Stage Card',
    'extensions': <String, dynamic>{'airi': airi},
  },
};

/// Pumps [ModelStage] for [cardId] under a [MaterialApp] and flushes the
/// single fake-RPC hop the widget makes before settling on its final face.
Future<void> _pumpStage(
  WidgetTester tester,
  FakeChatClient client,
  String? cardId, {
  ModelBackendRegistry? backends,
  ModelAssetResolver? resolver,
  Stream<LipSyncRmsData>? frames,
  String? actorId,
  StageRenderState? render,
  void Function(ModelStageStatus)? onStatus,
}) async {
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: ModelStage(
          client: client,
          cardId: cardId,
          backends: backends,
          resolver: resolver,
          frames: frames,
          actorId: actorId,
          render: render,
          onStatus: onStatus,
        ),
      ),
    ),
  );
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 1));
}

FakeChatClient _clientWith(
  RpcReply Function(String action, Map<String, dynamic>? payload) handler,
) {
  final client = FakeChatClient();
  addTearDown(client.dispose);
  client.onCall = handler;
  return client;
}

/// Serves [card] for `cards.get` and [resolveData] for
/// `display-model.resolve`. When [resolveData] is null the resolve reply is
/// an RPC error carrying [resolveCode] / [resolveMessage].
FakeChatClient _catalogClient({
  required Map<String, dynamic> card,
  Map<String, dynamic>? resolveData,
  String resolveCode = 'model-not-found',
  String resolveMessage = 'No such display model.',
}) => _clientWith((action, payload) {
  if (action == 'cards.get') {
    return RpcReply(
      action: action,
      ok: true,
      data: <String, dynamic>{'card': card},
    );
  }
  if (resolveData != null) {
    return RpcReply(action: action, ok: true, data: resolveData);
  }
  return RpcReply(
    action: action,
    ok: false,
    error: RpcError(code: resolveCode, message: resolveMessage),
  );
});

Map<String, dynamic> _resolveReply({
  required String format,
  required String source,
  String file = '',
  String url = '',
  String id = 'cat-1',
}) => <String, dynamic>{
  'id': id,
  'name': 'Catalog model',
  'format': format,
  'source': source,
  'file': file,
  'url': url,
};

const ModelAssetRef _presentVrm = ModelAssetRef(
  kind: ModelKind.vrm,
  source: 'file',
  value: '/models/a.vrm',
);

void main() {
  group('ModelKind.fromWireName aliases and wireName', () {
    test('each wire alias maps to its canonical kind', () {
      expect(ModelKind.fromWireName('none'), ModelKind.none);
      expect(ModelKind.fromWireName('vrm'), ModelKind.vrm);
      // Retired catalog formats degrade to VRM; they never name a purged kind.
      expect(ModelKind.fromWireName('live2d-zip'), ModelKind.vrm);
      expect(ModelKind.fromWireName('live2d-directory'), ModelKind.vrm);
      expect(ModelKind.fromWireName('pmx-zip'), ModelKind.vrm);
      expect(ModelKind.fromWireName('pmx-directory'), ModelKind.vrm);
      expect(ModelKind.fromWireName('pmd'), ModelKind.vrm);
      expect(ModelKind.fromWireName('spine-zip'), ModelKind.vrm);
    });

    test('unknown, empty and null wire names fall back to none', () {
      expect(ModelKind.fromWireName('gltf'), ModelKind.none);
      expect(ModelKind.fromWireName(''), ModelKind.none);
      expect(ModelKind.fromWireName(null), ModelKind.none);
    });

    test('wireName round-trips the enum name for every kind', () {
      expect(ModelKind.none.wireName, 'none');
      expect(ModelKind.vrm.wireName, 'vrm');
      expect(ModelKind.tachie.wireName, 'tachie');
    });
  });

  group('DisplayModel.problem source branches', () {
    test('a null source with a present value is healthy', () {
      const model = DisplayModel(
        kind: ModelKind.vrm,
        asset: ModelAssetRef(kind: ModelKind.vrm, value: '/models/a.vrm'),
      );
      expect(model.problem, isNull);
      expect(model.problemCode, isNull);
    });

    test('an unknown source is an invalid-asset problem naming the source', () {
      const model = DisplayModel(
        kind: ModelKind.vrm,
        asset: ModelAssetRef(
          kind: ModelKind.vrm,
          source: 'magnet',
          value: '/models/a.vrm',
        ),
      );
      expect(model.problem, 'Invalid model asset: unknown source "magnet".');
      expect(model.problemCode, DisplayModel.invalidAssetCode);
    });

    test('a healthy file model has no problem and no code', () {
      const model = DisplayModel(kind: ModelKind.vrm, asset: _presentVrm);
      expect(model.problem, isNull);
      expect(model.problemCode, isNull);
    });

    test('an unknown source stays invalid even with a wasm-ish value', () {
      // The pure mapping is asserted here; the widget-level face of the same
      // branch is covered by 'an unknown-source asset is a loud
      // invalid-asset error' below.
      const model = DisplayModel(
        kind: ModelKind.vrm,
        asset: ModelAssetRef(
          kind: ModelKind.vrm,
          source: 'magnet',
          value: 'magnet:?xt=urn:btih:abc',
        ),
      );
      expect(model.problem, contains('unknown source "magnet"'));
      expect(model.problemCode, DisplayModel.invalidAssetCode);
    });
  });

  group('ModelStageError', () {
    test('toString names the code and message', () {
      const error = ModelStageError('missing-asset', 'No file or URL.');
      expect(
        error.toString(),
        'ModelStageError(missing-asset): No file or URL.',
      );
      expect(error.code, 'missing-asset');
      expect(error.message, 'No file or URL.');
    });
  });

  group('resolveDisplayModel', () {
    test('a null displayModelId returns the model untouched, no RPC', () async {
      final client = _clientWith((action, payload) {
        throw StateError('must not be called for action $action');
      });
      const model = DisplayModel(kind: ModelKind.vrm, asset: _presentVrm);
      final resolved = await resolveDisplayModel(client, model);
      expect(identical(resolved, model), isTrue);
      expect(resolved.kind, ModelKind.vrm);
    });

    test(
      'a whitespace-only displayModelId returns the model untouched',
      () async {
        final client = _clientWith((action, payload) {
          throw StateError('must not be called');
        });
        const model = DisplayModel(kind: ModelKind.none, displayModelId: '   ');
        final resolved = await resolveDisplayModel(client, model);
        expect(identical(resolved, model), isTrue);
      },
    );

    test('a catalog RPC failure becomes a typed ModelStageError', () async {
      final client = _catalogClient(
        card: _card(<String, dynamic>{'displayModelId': 'gone'}),
        resolveCode: 'model-not-found',
        resolveMessage: 'Catalog has no such model.',
      );
      const model = DisplayModel(kind: ModelKind.none, displayModelId: 'gone');
      await expectLater(
        resolveDisplayModel(client, model),
        throwsA(
          isA<ModelStageError>()
              .having((e) => e.code, 'code', 'model-not-found')
              .having(
                (e) => e.message,
                'message',
                'Catalog has no such model.',
              ),
        ),
      );
    });

    test(
      'a catalog RPC failure without a code uses the fallback code',
      () async {
        // A protocol failure (malformed reply) carries no code, so
        // resolveDisplayModel must substitute 'display-model-unresolved'.
        final client = _clientWith((action, payload) {
          if (action == 'display-model.resolve') {
            // Missing required string fields -> protocol DaemonClientException
            // with a null code.
            return RpcReply(
              action: action,
              ok: true,
              data: <String, dynamic>{'id': 'x'},
            );
          }
          return RpcReply(action: action, ok: true, data: <String, dynamic>{});
        });
        const model = DisplayModel(kind: ModelKind.none, displayModelId: 'x');
        await expectLater(
          resolveDisplayModel(client, model),
          throwsA(
            isA<ModelStageError>().having(
              (e) => e.code,
              'code',
              'display-model-unresolved',
            ),
          ),
        );
      },
    );

    test(
      'an unknown catalog format fails as display-model-unresolved',
      () async {
        final client = _catalogClient(
          card: _card(<String, dynamic>{'displayModelId': 'cat-1'}),
          resolveData: _resolveReply(
            format: 'gltf',
            source: 'file',
            file: '/models/a.gltf',
          ),
        );
        const model = DisplayModel(
          kind: ModelKind.none,
          displayModelId: 'cat-1',
        );
        await expectLater(
          resolveDisplayModel(client, model),
          throwsA(
            isA<ModelStageError>()
                .having((e) => e.code, 'code', 'display-model-unresolved')
                .having((e) => e.message, 'message', 'unknown model kind'),
          ),
        );
      },
    );

    test('a catalog entry with neither file nor url fails loudly', () async {
      final client = _catalogClient(
        card: _card(<String, dynamic>{'displayModelId': 'cat-1'}),
        resolveData: _resolveReply(format: 'vrm', source: 'file'),
      );
      const model = DisplayModel(kind: ModelKind.none, displayModelId: 'cat-1');
      await expectLater(
        resolveDisplayModel(client, model),
        throwsA(
          isA<ModelStageError>()
              .having((e) => e.code, 'code', 'display-model-unresolved')
              .having((e) => e.message, 'message', 'missing asset value'),
        ),
      );
    });

    test('a catalog file value wins over an empty url', () async {
      final client = _catalogClient(
        card: _card(<String, dynamic>{'displayModelId': 'cat-1'}),
        resolveData: _resolveReply(
          format: 'pmx-directory',
          source: 'file',
          file: '/models/m.pmx',
        ),
      );
      const model = DisplayModel(kind: ModelKind.none, displayModelId: 'cat-1');
      final resolved = await resolveDisplayModel(client, model);
      expect(resolved.kind, ModelKind.vrm);
      expect(resolved.asset?.value, '/models/m.pmx');
      expect(resolved.asset?.source, 'file');
      expect(resolved.displayModelId, 'cat-1');
      expect(resolved.problem, isNull);
    });

    test('a catalog url is used when the file value is empty', () async {
      final client = _catalogClient(
        card: _card(<String, dynamic>{'displayModelId': 'cat-1'}),
        resolveData: _resolveReply(
          format: 'live2d-directory',
          source: 'url',
          url: 'https://example.com/m.zip',
        ),
      );
      const model = DisplayModel(kind: ModelKind.none, displayModelId: 'cat-1');
      final resolved = await resolveDisplayModel(client, model);
      expect(resolved.kind, ModelKind.vrm);
      expect(resolved.asset?.value, 'https://example.com/m.zip');
      expect(resolved.asset?.source, 'url');
      expect(resolved.problem, isNull);
    });

    test('every catalog format alias resolves to its kind', () async {
      final cases = <String, ModelKind>{
        'vrm': ModelKind.vrm,
        // Retired formats degrade to VRM instead of naming a purged kind.
        'live2d-zip': ModelKind.vrm,
        'live2d-directory': ModelKind.vrm,
        'pmx-zip': ModelKind.vrm,
        'pmx-directory': ModelKind.vrm,
        'pmd': ModelKind.vrm,
        'spine-zip': ModelKind.vrm,
      };
      for (final entry in cases.entries) {
        final client = _catalogClient(
          card: _card(<String, dynamic>{'displayModelId': 'cat-1'}),
          resolveData: _resolveReply(
            format: entry.key,
            source: 'file',
            file: '/models/m.bin',
          ),
        );
        const model = DisplayModel(
          kind: ModelKind.none,
          displayModelId: 'cat-1',
        );
        final resolved = await resolveDisplayModel(client, model);
        expect(resolved.kind, entry.value, reason: entry.key);
        expect(resolved.asset?.value, '/models/m.bin', reason: entry.key);
      }
    });
  });

  group('ModelStage widget error mapping', () {
    testWidgets('an unknown-source asset is a loud invalid-asset error', (
      tester,
    ) async {
      final client = _catalogClient(
        card: _card(<String, dynamic>{
          'vrm': <String, dynamic>{'source': 'magnet', 'file': '/models/a.vrm'},
        }),
      );
      await _pumpStage(tester, client, 'card-1');

      expect(find.byIcon(Icons.error_outline), findsOneWidget);
      expect(find.textContaining('unknown source "magnet"'), findsOneWidget);
      expect(
        find.textContaining(DisplayModel.invalidAssetCode),
        findsOneWidget,
      );
      expect(find.text('No display model'), findsNothing);
      expect(find.byType(NativeModelSurface), findsNothing);
    });

    testWidgets('a catalog RPC failure surfaces its code and message', (
      tester,
    ) async {
      final client = _catalogClient(
        card: _card(<String, dynamic>{'displayModelId': 'gone'}),
        resolveCode: 'model-not-found',
        resolveMessage: 'Catalog has no such model.',
      );
      await _pumpStage(tester, client, 'card-1');

      expect(find.byIcon(Icons.error_outline), findsOneWidget);
      expect(find.textContaining('Catalog has no such model.'), findsOneWidget);
      expect(find.textContaining('model-not-found'), findsOneWidget);
      expect(find.text('No display model'), findsNothing);
    });

    testWidgets('an unknown catalog format is a loud unresolved error', (
      tester,
    ) async {
      final client = _catalogClient(
        card: _card(<String, dynamic>{'displayModelId': 'cat-1'}),
        resolveData: _resolveReply(
          format: 'gltf',
          source: 'file',
          file: '/models/a.gltf',
        ),
      );
      await _pumpStage(tester, client, 'card-1');

      expect(find.byIcon(Icons.error_outline), findsOneWidget);
      expect(find.textContaining('unknown model kind'), findsOneWidget);
      expect(find.textContaining('display-model-unresolved'), findsOneWidget);
    });

    testWidgets('a catalog entry without an asset value fails loudly', (
      tester,
    ) async {
      final client = _catalogClient(
        card: _card(<String, dynamic>{'displayModelId': 'cat-1'}),
        resolveData: _resolveReply(format: 'vrm', source: 'file'),
      );
      await _pumpStage(tester, client, 'card-1');

      expect(find.byIcon(Icons.error_outline), findsOneWidget);
      expect(find.textContaining('missing asset value'), findsOneWidget);
      expect(find.textContaining('display-model-unresolved'), findsOneWidget);
    });

    testWidgets('a non-daemon catalog failure is named by type only', (
      tester,
    ) async {
      final client = _clientWith((action, payload) {
        if (action == 'cards.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'card': _card(<String, dynamic>{'displayModelId': 'cat-1'}),
            },
          );
        }
        throw StateError('secret socket text');
      });
      await _pumpStage(tester, client, 'card-1');

      expect(find.byIcon(Icons.error_outline), findsOneWidget);
      expect(find.textContaining('StateError'), findsOneWidget);
      expect(find.textContaining('secret socket text'), findsNothing);
      expect(find.textContaining('load-failed'), findsOneWidget);
    });

    testWidgets('a catalog-resolved pmx-directory reaches the native surface', (
      tester,
    ) async {
      final client = _catalogClient(
        card: _card(<String, dynamic>{'displayModelId': 'cat-1'}),
        resolveData: _resolveReply(
          format: 'pmx-directory',
          source: 'file',
          file: '/models/m.pmx',
        ),
      );
      await _pumpStage(tester, client, 'card-1');

      final surface = tester.widget<NativeModelSurface>(
        find.byType(NativeModelSurface),
      );
      // Retired catalog format degrades to VRM on the native surface.
      expect(surface.model.kind, ModelKind.vrm);
      expect(surface.model.asset?.value, '/models/m.pmx');
    });
  });

  group('ModelStage default backend registry', () {
    testWidgets(
      'without injected backends a valid model still builds a surface '
      'whose default registry registers a backend per supported kind',
      (tester) async {
        final client = _catalogClient(
          card: _card(<String, dynamic>{
            'vrm': <String, dynamic>{
              'source': 'url',
              'url': 'https://example.com/m.vrm',
            },
          }),
        );
        // No `backends`/`resolver` injected: initState must construct the
        // default MethodChannel-backed registry (line 340) and the default
        // resolver. `debugDefaultTargetPlatformOverride` is set to linux so
        // the create-arm (supported kinds) is the branch under test; on the
        // bare test host the passage would take the unavailable arm instead.
        // The channel has no handler in tests, so the surface reports the
        // remote-asset/downloader face rather than crashing.
        debugDefaultTargetPlatformOverride = TargetPlatform.linux;
        addTearDown(() => debugDefaultTargetPlatformOverride = null);
        await _pumpStage(tester, client, 'card-1');

        final surface = tester.widget<NativeModelSurface>(
          find.byType(NativeModelSurface),
        );
        expect(surface.model.kind, ModelKind.vrm);
        expect(surface.backends, isNotNull);
        for (final kind in supportedModelKinds(defaultTargetPlatform)) {
          expect(
            surface.backends.backendFor(kind).kind,
            kind,
            reason: 'default registry backend for $kind',
          );
          expect(
            surface.backends.backendFor(kind),
            isA<MethodChannelModelBackend>(),
            reason: 'default create arm for $kind',
          );
        }
        // Frames/actor/render/onStatus pass straight through the router.
        expect(surface.frames, isNull);
        expect(surface.actorId, isNull);
        expect(surface.render, isNull);
        expect(surface.onStatus, isNull);
      },
    );

    testWidgets('frames, actorId, render and onStatus are forwarded verbatim', (
      tester,
    ) async {
      final frames = StreamController<LipSyncRmsData>();
      addTearDown(frames.close);
      final render = StageRenderState(actorId: 'actor-9');
      addTearDown(render.dispose);
      ModelStageStatus? seen;
      final client = _catalogClient(
        card: _card(<String, dynamic>{
          'vrm': <String, dynamic>{
            'source': 'url',
            'url': 'https://example.com/m.vrm',
          },
        }),
      );
      final backend = RecordingModelBackend(ModelKind.vrm);
      addTearDown(backend.progressController.close);
      final backends = ModelBackendRegistry(<ModelKind, ModelBackend>{
        ModelKind.vrm: backend,
      });
      await _pumpStage(
        tester,
        client,
        'card-1',
        backends: backends,
        frames: frames.stream,
        actorId: 'actor-9',
        render: render,
        onStatus: (status) => seen = status,
      );

      final surface = tester.widget<NativeModelSurface>(
        find.byType(NativeModelSurface),
      );
      expect(surface.frames, isNotNull);
      expect(surface.actorId, 'actor-9');
      expect(identical(surface.render, render), isTrue);
      expect(surface.onStatus, isNotNull);
      // The status callback is live: invoking the surface's stored closure
      // records the status the shell would receive.
      surface.onStatus!(ModelStageStatus.resolving);
      expect(seen, ModelStageStatus.resolving);
    });
  });
}
