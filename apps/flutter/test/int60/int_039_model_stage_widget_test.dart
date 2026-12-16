// SPDX-License-Identifier: MIT

// Widget integration coverage for ModelStage: kind-based routing across model
// formats and unavailable fallback states, expression/lip-sync cue updates,
// layout rebuild on card change, and clean disposal. Every asset is synthetic
// and local; no platform channel, network, or daemon is involved.

import 'dart:async';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_runtime.dart';
import 'package:anima_control/features/stage/native_model_surface.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/ui/model_stage.dart';

import '../support/fakes.dart';

Map<String, dynamic> _cardWith(Map<String, dynamic> airi) => <String, dynamic>{
  'spec': 'chara_card_v3',
  'data': <String, dynamic>{
    'name': 'Stage Card',
    'extensions': <String, dynamic>{'airi': airi},
  },
};

Future<void> _settle(WidgetTester tester) async {
  await tester.pump();
  for (var i = 0; i < 8; i++) {
    await tester.runAsync(() async {
      await Future<void>.delayed(const Duration(milliseconds: 10));
    });
    await tester.pump(const Duration(milliseconds: 10));
  }
  for (var i = 0; i < 20; i++) {
    await tester.pump(const Duration(milliseconds: 10));
  }
}

void main() {
  group('ModelStage widget', () {
    late Directory temp;
    late File vrmAsset;
    late FakeChatClient client;
    late RecordingModelBackend vrmBackend;

    setUp(() async {
      temp = await Directory.systemTemp.createTemp('int039-model-stage-');
      vrmAsset = File('${temp.path}${Platform.pathSeparator}model.vrm')
        ..writeAsBytesSync(<int>[1, 2, 3]);
      client = FakeChatClient();
      vrmBackend = RecordingModelBackend(ModelKind.vrm);
    });

    tearDown(() async {
      client.dispose();
      if (await temp.exists()) await temp.delete(recursive: true);
    });

    Future<void> pumpModelStage(
      WidgetTester tester, {
      required String? cardId,
      Map<String, dynamic>? card,
      ModelBackendRegistry? backends,
      ModelAssetResolver? resolver,
      Stream<LipSyncRmsData>? frames,
    }) async {
      client.onCall = (action, payload) {
        if (action == 'cards.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'card': card ?? _cardWith(<String, dynamic>{}),
            },
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ModelStage(
              client: client,
              cardId: cardId,
              backends: backends,
              resolver: resolver,
              frames: frames,
            ),
          ),
        ),
      );
      await _settle(tester);
    }

    testWidgets('renders the placeholder with no card id and never errors',
        (tester) async {
      await pumpModelStage(tester, cardId: null);

      expect(find.text('No display model'), findsOneWidget);
      expect(find.byIcon(Icons.error_outline), findsNothing);
    });

    testWidgets('renders a native VRM surface for a valid local file asset',
        (tester) async {
      await pumpModelStage(
        tester,
        cardId: 'card-1',
        card: _cardWith(<String, dynamic>{
          'vrm': <String, dynamic>{
            'source': 'file',
            'file': vrmAsset.path,
          },
        }),
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: vrmBackend,
        }),
        resolver: ModelAssetResolver(cacheDirectory: temp),
      );

      expect(find.byType(NativeModelSurface), findsOneWidget);
      final surface = tester.widget<NativeModelSurface>(
        find.byType(NativeModelSurface),
      );
      expect(surface.model.kind, ModelKind.vrm);
      expect(surface.model.asset?.value, vrmAsset.path);
      expect(vrmBackend.loaded, hasLength(1));
      expect(find.text('No display model'), findsNothing);
    });

    testWidgets('a missing local asset fails inside the native surface',
        (tester) async {
      await pumpModelStage(
        tester,
        cardId: 'card-1',
        card: _cardWith(<String, dynamic>{
          'vrm': <String, dynamic>{
            'source': 'file',
            'file': '${temp.path}${Platform.pathSeparator}missing.vrm',
          },
        }),
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: vrmBackend,
        }),
        resolver: ModelAssetResolver(cacheDirectory: temp),
      );

      expect(find.byType(NativeModelSurface), findsOneWidget);
      expect(vrmBackend.loaded, isEmpty);
      expect(find.text('No display model'), findsNothing);
      expect(
        find.textContaining('The model file does not exist on this device'),
        findsOneWidget,
      );
    });

    testWidgets('an unavailable Live2D (Cubism license) fails loudly', (tester) async {
      await pumpModelStage(
        tester,
        cardId: 'card-1',
        card: _cardWith(<String, dynamic>{
          'live2d': <String, dynamic>{
            'source': 'file',
            'file': vrmAsset.path,
          },
        }),
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.live2d: const UnavailableModelBackend(
            ModelKind.live2d,
            ModelRuntimeBlocker.cubismLicense,
          ),
        }),
        resolver: ModelAssetResolver(cacheDirectory: temp),
      );

      expect(find.byType(NativeModelSurface), findsOneWidget);
      expect(
        find.textContaining('Live2D needs a user-fetched Cubism Core'),
        findsOneWidget,
      );
      expect(find.text('No display model'), findsNothing);
    });

    testWidgets('an id-only unknown model kind is a loud unresolved error', (tester) async {
      await pumpModelStage(
        tester,
        cardId: 'card-1',
        card: _cardWith(<String, dynamic>{
          'displayModelId': 'live2d-test',
        }),
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: vrmBackend,
        }),
        resolver: ModelAssetResolver(cacheDirectory: temp),
      );

      expect(find.byType(NativeModelSurface), findsNothing);
      expect(find.byIcon(Icons.error_outline), findsOneWidget);
      expect(find.textContaining('display-model-unresolved'), findsOneWidget);
      expect(find.text('No display model'), findsNothing);
    });

    testWidgets('expression cues from daemon emotion.tag update the cue badge', (tester) async {
      await pumpModelStage(
        tester,
        cardId: 'card-1',
        card: _cardWith(<String, dynamic>{
          'vrm': <String, dynamic>{
            'source': 'file',
            'file': vrmAsset.path,
          },
        }),
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: vrmBackend,
        }),
        resolver: ModelAssetResolver(cacheDirectory: temp),
      );

      client.emitEvent(const GatewayEventFrame(
        topic: EventTopic.emotionTag,
        rawTopic: 'emotion.tag',
        data: <String, dynamic>{
          'tag': 'happy',
          'kind': 'emotion',
          'intensity': 0.9,
          'actor_id': null,
          'seq': 1,
          'ts_ms': 1700000000000,
        },
      ));
      await _settle(tester);

      expect(find.text('emotion happy'), findsOneWidget);
      expect(vrmBackend.emotions, hasLength(1));
      expect(vrmBackend.emotions.single.tag, 'happy');
    });

    testWidgets('real lip-sync frames update the backend weight', (tester) async {
      final frames = StreamController<LipSyncRmsData>.broadcast();
      addTearDown(frames.close);

      await pumpModelStage(
        tester,
        cardId: 'card-1',
        card: _cardWith(<String, dynamic>{
          'vrm': <String, dynamic>{
            'source': 'file',
            'file': vrmAsset.path,
          },
        }),
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: vrmBackend,
        }),
        resolver: ModelAssetResolver(cacheDirectory: temp),
        frames: frames.stream,
      );

      frames.add(const LipSyncRmsData(
        actorId: 'character-7',
        level: 0.6,
        seq: 3,
        tsMs: 1700000000100,
      ));
      await _settle(tester);

      expect(vrmBackend.lipSyncWeights, hasLength(1));
      expect(vrmBackend.lipSyncWeights.single, 0.6);
    });

    testWidgets('changing the card id rebuilds the routed surface', (tester) async {
      await pumpModelStage(
        tester,
        cardId: 'card-a',
        card: _cardWith(<String, dynamic>{
          'vrm': <String, dynamic>{
            'source': 'file',
            'file': vrmAsset.path,
          },
        }),
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: vrmBackend,
        }),
        resolver: ModelAssetResolver(cacheDirectory: temp),
      );
      expect(find.byType(NativeModelSurface), findsOneWidget);
      expect(find.text('No display model'), findsNothing);

      await pumpModelStage(
        tester,
        cardId: null,
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: vrmBackend,
        }),
        resolver: ModelAssetResolver(cacheDirectory: temp),
      );
      expect(find.byType(NativeModelSurface), findsNothing);
      expect(find.text('No display model'), findsOneWidget);
    });

    testWidgets('disposal releases the native backend and event listener', (tester) async {
      await pumpModelStage(
        tester,
        cardId: 'card-1',
        card: _cardWith(<String, dynamic>{
          'vrm': <String, dynamic>{
            'source': 'file',
            'file': vrmAsset.path,
          },
        }),
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: vrmBackend,
        }),
        resolver: ModelAssetResolver(cacheDirectory: temp),
      );
      expect(vrmBackend.loaded, hasLength(1));
      expect(vrmBackend.disposed, isEmpty);

      await tester.pumpWidget(const MaterialApp(home: SizedBox()));
      await _settle(tester);

      expect(vrmBackend.disposed, hasLength(1));
    });
  });
}
