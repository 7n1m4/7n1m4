// SPDX-License-Identifier: MIT

// Exhaustive path coverage for the Flutter character-rendering pipeline:
// ModelStageRuntime (stale loads, seq guards, setOptions, failures),
// MethodChannelModelBackend (missing-plugin/PlatformException mapping,
// malformed replies, load-progress callback), and NativeModelSurface
// placement/settings/paused behavior across VRM, Spine, MMD and Live2D.
// No GPU, no daemon, no platform channel beyond mocks.

import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';
import 'package:material_ui/material_ui.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/model_stage_runtime.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/features/stage/native_model_surface.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/ui/model_stage.dart';

import 'support/fakes.dart';

class _InMemoryResolver extends ModelAssetResolver {
  _InMemoryResolver(this.file) : super(cacheDirectory: Directory.systemTemp);
  final File file;
  @override
  Future<ResolvedModelAsset> resolve(DisplayModel model) async =>
      ResolvedModelAsset(
        path: file.absolute.path,
        source: 'file',
        originalValue: file.path,
        fingerprint: 'synthetic',
        byteLength: 3,
      );
}

class _ThrowingResolver extends ModelAssetResolver {
  _ThrowingResolver() : super(cacheDirectory: Directory.systemTemp);
  @override
  Future<ResolvedModelAsset> resolve(DisplayModel model) async =>
      throw const ModelAssetException('asset-missing', 'No local asset.');
}

/// Client double serving per-section settings maps.
class _SettingsClient extends FakeChatClient {
  _SettingsClient(this.sections);
  final Map<String, Map<String, dynamic>> sections;
  final List<String> requestedSections = <String>[];

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    requestedSections.add(section);
    return sections[section] ?? const <String, dynamic>{};
  }
}

DisplayModel _model(ModelKind kind, String path) => DisplayModel(
  kind: kind,
  asset: ModelAssetRef(kind: kind, source: 'file', value: path),
  displayModelId: 'hero',
);

StageExpressionCue _cue(int seq) => StageExpressionCue(
  tag: 'happy',
  kind: 'emotion',
  intensity: 0.8,
  actorId: 'pet-1',
  seq: seq,
  tsMs: 1700000000200,
);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('ModelStageRuntime paths', () {
    late Directory temp;
    late File file;
    late RecordingModelBackend backend;
    late ModelStageRuntime runtime;

    setUp(() async {
      temp = await Directory.systemTemp.createTemp('pipeline-runtime-');
      file = File('${temp.path}${Platform.pathSeparator}model.vrm')
        ..writeAsBytesSync(<int>[1, 2, 3]);
      backend = RecordingModelBackend(ModelKind.vrm);
      runtime = ModelStageRuntime(
        resolver: _InMemoryResolver(file),
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: backend,
        }),
      );
      addTearDown(runtime.dispose);
    });

    tearDown(() async {
      if (await temp.exists()) await temp.delete(recursive: true);
    });

    test(
      'stale load A resolving after B is disposed immediately, B stays active',
      () async {
        final entered = Completer<void>();
        final gate = Completer<void>();
        var calls = 0;
        backend.onLoad = (_) async {
          calls++;
          if (calls == 1) {
            entered.complete();
            await gate.future;
          }
        };

        final pendingA = runtime.load(_model(ModelKind.vrm, file.path));
        await entered.future;
        await runtime.load(_model(ModelKind.vrm, file.path));
        final activeB = runtime.snapshot.handle;
        expect(runtime.snapshot.status, ModelStageStatus.ready);
        expect(activeB, isNotNull);

        gate.complete();
        await pendingA;

        expect(backend.loaded, hasLength(2));
        // B loaded first (no gate), so it owns recording-vrm-0; the stale
        // A handle (recording-vrm-1) is disposed as soon as it resolves.
        expect(activeB!.id, 'recording-vrm-0');
        expect(backend.disposed.map((h) => h.id), <String>['recording-vrm-1']);
        expect(runtime.snapshot.status, ModelStageStatus.ready);
        expect(runtime.snapshot.handle, same(activeB));
      },
    );

    group('lipSync(frame, actorId:)', () {
      test('drops frames for the wrong actor', () async {
        await runtime.load(_model(ModelKind.vrm, file.path));
        await runtime.lipSync(
          const LipSyncRmsData(actorId: 'other', level: 1.0, seq: 1, tsMs: 1),
          actorId: 'pet-1',
        );
        expect(backend.lipSyncWeights, isEmpty);
      });

      test('drops equal and lower seq frames, forwards monotonic seq', () async {
        await runtime.load(_model(ModelKind.vrm, file.path));
        await runtime.lipSync(
          const LipSyncRmsData(actorId: 'pet-1', level: 0.5, seq: 10, tsMs: 1),
        );
        await runtime.lipSync(
          const LipSyncRmsData(actorId: 'pet-1', level: 1.0, seq: 10, tsMs: 2),
        );
        await runtime.lipSync(
          const LipSyncRmsData(actorId: 'pet-1', level: 1.0, seq: 9, tsMs: 3),
        );
        expect(backend.lipSyncWeights, hasLength(1));

        await runtime.lipSync(
          const LipSyncRmsData(actorId: 'pet-1', level: 0.5, seq: 11, tsMs: 4),
        );
        expect(backend.lipSyncWeights, hasLength(2));
      });
    });

    group('emotion(cue)', () {
      test('drops equal and lower seq cues, forwards monotonic seq', () async {
        await runtime.load(_model(ModelKind.vrm, file.path));
        await runtime.emotion(_cue(10));
        await runtime.emotion(_cue(10));
        await runtime.emotion(_cue(3));
        expect(backend.emotions.map((c) => c.seq), <int>[10]);

        await runtime.emotion(_cue(11));
        expect(backend.emotions.map((c) => c.seq), <int>[10, 11]);
      });
    });

    group('setOptions(options)', () {
      test('is a no-op before ready', () async {
        await runtime.setOptions(<String, dynamic>{'maxFps': 30});
        expect(backend.optionsUpdates, isEmpty);
      });

      test('forwards to the active handle when ready', () async {
        await runtime.load(_model(ModelKind.vrm, file.path));
        await runtime.setOptions(<String, dynamic>{'maxFps': 30});
        expect(backend.optionsUpdates, <Map<String, dynamic>>[
          <String, dynamic>{'maxFps': 30},
        ]);
      });

      test('is a no-op after clear()', () async {
        await runtime.load(_model(ModelKind.vrm, file.path));
        await runtime.clear();
        await runtime.setOptions(<String, dynamic>{'maxFps': 30});
        expect(backend.optionsUpdates, isEmpty);
      });

      test('is a no-op after dispose()', () async {
        final isolated = ModelStageRuntime(
          resolver: _InMemoryResolver(file),
          backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
            ModelKind.vrm: backend,
          }),
        );
        await isolated.load(_model(ModelKind.vrm, file.path));
        await isolated.dispose();
        await isolated.setOptions(<String, dynamic>{'maxFps': 30});
        expect(backend.optionsUpdates, isEmpty);
      });
    });

    test('clear() disposes the active handle and resets to none', () async {
      await runtime.load(_model(ModelKind.vrm, file.path));
      final handle = runtime.snapshot.handle;
      expect(handle, isNotNull);

      await runtime.clear();

      expect(backend.disposed, hasLength(1));
      expect(backend.disposed.single, same(handle));
      expect(runtime.snapshot.status, ModelStageStatus.none);
      expect(runtime.snapshot.handle, isNull);
    });

    test(
      'resolver ModelAssetException transitions to failed with typed error',
      () async {
        final failing = ModelStageRuntime(
          resolver: _ThrowingResolver(),
          backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
            ModelKind.vrm: backend,
          }),
        );
        addTearDown(failing.dispose);

        await failing.load(_model(ModelKind.vrm, file.path));

        expect(failing.snapshot.status, ModelStageStatus.failed);
        expect(failing.snapshot.error, isA<ModelAssetException>());
        expect(
          (failing.snapshot.error as ModelAssetException).code,
          'asset-missing',
        );
        expect(backend.loaded, isEmpty);
      },
    );

    test(
      'backend ModelBackendException transitions to failed with typed error',
      () async {
        backend.onLoad = (_) async => throw const ModelBackendException(
          'runtime-unavailable',
          'No native renderer.',
        );

        await runtime.load(_model(ModelKind.vrm, file.path));

        expect(runtime.snapshot.status, ModelStageStatus.failed);
        final error = runtime.snapshot.error;
        expect(error, isA<ModelBackendException>());
        expect((error as ModelBackendException).code, 'runtime-unavailable');
      },
    );
  });

  group('MethodChannelModelBackend paths', () {
    const asset = ResolvedModelAsset(
      path: '/models/test.vrm',
      source: 'file',
      originalValue: '/models/test.vrm',
      fingerprint: 'synthetic',
      byteLength: 3,
    );
    const handle = NativeModelHandle('h-1', textureId: 7);
    final channels = <MethodChannel>[];

    MethodChannelModelBackend backendFor(
      String suffix,
      Future<dynamic> Function(MethodCall call)? handler,
    ) {
      final channelName = '$kAnimaRenderChannelPrefix$suffix';
      final channel = MethodChannel(channelName);
      channels.add(channel);
      final messenger =
          TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, handler);
      return MethodChannelModelBackend(
        ModelKind.vrm,
        channelName,
        channel: channel,
      );
    }

    tearDown(() {
      final messenger =
          TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
      for (final channel in channels) {
        messenger.setMockMethodCallHandler(channel, null);
        channel.setMethodCallHandler(null);
      }
      channels.clear();
    });

    test(
      'MissingPluginException on load throws runtime-unavailable',
      () async {
        final backend = backendFor(
          'missing-load',
          (call) async => throw MissingPluginException('no plugin'),
        );
        await expectLater(
          backend.load(asset),
          throwsA(
            isA<ModelBackendException>().having(
              (e) => e.code,
              'code',
              'runtime-unavailable',
            ),
          ),
        );
      },
    );

    test('MissingPluginException on setOptions is silently ignored', () async {
      final backend = backendFor(
        'missing-options',
        (call) async => throw MissingPluginException('no plugin'),
      );
      await expectLater(
        backend.setOptions(handle, <String, dynamic>{'maxFps': 30}),
        completes,
      );
    });

    group('PlatformException maps to typed ModelBackendException', () {
      Future<dynamic> boom(MethodCall call) async =>
          throw PlatformException(code: 'native-boom', message: 'boom');

      test('on load', () async {
        final backend = backendFor('pe-load', boom);
        await expectLater(
          backend.load(asset),
          throwsA(
            isA<ModelBackendException>().having(
              (e) => e.code,
              'code',
              'native-boom',
            ),
          ),
        );
      });

      test('on setOptions', () async {
        final backend = backendFor('pe-options', boom);
        await expectLater(
          backend.setOptions(handle, <String, dynamic>{'maxFps': 30}),
          throwsA(
            isA<ModelBackendException>().having(
              (e) => e.code,
              'code',
              'native-boom',
            ),
          ),
        );
      });

      test('on setLipSync', () async {
        final backend = backendFor('pe-lip', boom);
        await expectLater(
          backend.setLipSync(handle, 0.5),
          throwsA(isA<ModelBackendException>()),
        );
      });

      test('on setEmotion', () async {
        final backend = backendFor('pe-emotion', boom);
        await expectLater(
          backend.setEmotion(handle, _cue(1)),
          throwsA(isA<ModelBackendException>()),
        );
      });

      test('on setAmbientPhase', () async {
        final backend = backendFor('pe-ambient', boom);
        await expectLater(
          backend.setAmbientPhase(handle, 0.25),
          throwsA(isA<ModelBackendException>()),
        );
      });

      test('on dispose', () async {
        final backend = backendFor('pe-dispose', boom);
        await expectLater(
          backend.dispose(handle),
          throwsA(isA<ModelBackendException>()),
        );
      });
    });

    test('malformed load replies throw ModelBackendException loudly', () async {
      final cases = <Object?, String>{
        null: 'invalid',
        <String, dynamic>{'handle': '', 'textureId': 7}: 'invalid-handle',
        <String, dynamic>{'textureId': 7}: 'invalid-handle',
        <String, dynamic>{'handle': 'h-1'}: 'invalid-texture',
        <String, dynamic>{
          'handle': 'h-1',
          'textureId': kAnimaRenderNoTexture,
        }: 'invalid-texture',
      };
      var i = 0;
      for (final entry in cases.entries) {
        final reply = entry.key;
        final backend = backendFor('malformed-$i', (call) async => reply);
        i++;
        await expectLater(
          backend.load(asset),
          throwsA(
            isA<ModelBackendException>().having(
              (e) => e.code,
              'code',
              entry.value == 'invalid'
                  ? anything
                  : entry.value,
            ),
          ),
          reason: 'reply: $reply',
        );
      }
    });

    test('platform onLoadProgress emits on backend.loadProgress', () async {
      final backend = backendFor('progress', (call) async => null);
      final events = <ModelLoadProgress>[];
      final sub = backend.loadProgress.listen(events.add);
      addTearDown(sub.cancel);

      final messenger =
          TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
      await messenger.handlePlatformMessage(
        backend.channelName,
        const StandardMethodCodec().encodeMethodCall(
          const MethodCall('onLoadProgress', <String, dynamic>{
            'path': '/models/test.vrm',
            'stage': 'texture',
            'detail': '512x1024',
          }),
        ),
        (_) {},
      );
      await Future<void>.delayed(Duration.zero);

      expect(events, hasLength(1));
      expect(events.single.path, '/models/test.vrm');
      expect(events.single.stage, 'texture');
      expect(events.single.detail, '512x1024');
    });
  });

  group('NativeModelSurface paths', () {
    late Directory temp;
    late File file;

    setUp(() async {
      temp = await Directory.systemTemp.createTemp('pipeline-surface-');
      file = File('${temp.path}${Platform.pathSeparator}model.bin')
        ..writeAsBytesSync(<int>[1, 2, 3]);
    });

    tearDown(() async {
      if (await temp.exists()) await temp.delete(recursive: true);
    });

    Future<void> settle(WidgetTester tester) async {
      await tester.pump();
      for (var i = 0; i < 3; i++) {
        await tester.runAsync(() async {
          await Future<void>.delayed(const Duration(milliseconds: 10));
        });
        await tester.pump();
      }
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 10));
      }
    }

    Future<void> pumpSurface(
      WidgetTester tester, {
      required DaemonClient client,
      required DisplayModel model,
      required Map<ModelKind, ModelBackend> backends,
      StageRenderState? render,
    }) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: NativeModelSurface(
              client: client,
              model: model,
              backends: ModelBackendRegistry(backends),
              resolver: _InMemoryResolver(file),
              render: render,
            ),
          ),
        ),
      );
      await settle(tester);
    }

    bool hasTransformAtX(WidgetTester tester, double x) => tester
        .widgetList<Transform>(find.byType(Transform))
        .any((t) => t.transform.getTranslation().x == x);

    void expectBareTexture() {
      expect(find.byType(Texture), findsOneWidget);
      expect(
        find.ancestor(of: find.byType(Texture), matching: find.byType(Transform)),
        findsNothing,
      );
    }

    for (final kind in <ModelKind>[
      ModelKind.vrm,
      ModelKind.mmd,
      ModelKind.live2d,
    ]) {
      testWidgets(
        '${kind.name} applies positioning via Transform when non-identity',
        (tester) async {
          final backend = RecordingModelBackend(kind);
          final client = _SettingsClient(<String, Map<String, dynamic>>{
            'positioning': <String, dynamic>{
              'models': <String, dynamic>{
                'hero': <String, dynamic>{'x': 15, 'y': -5, 'scale': 1.5},
              },
            },
          });
          addTearDown(client.dispose);

          await pumpSurface(
            tester,
            client: client,
            model: _model(kind, file.path),
            backends: <ModelKind, ModelBackend>{kind: backend},
          );

          expect(find.byType(Texture), findsOneWidget);
          expect(hasTransformAtX(tester, 15), isTrue);
          expect(backend.loaded, hasLength(1));
        },
      );

      testWidgets(
        '${kind.name} renders bare SizedBox.expand when identity',
        (tester) async {
          final backend = RecordingModelBackend(kind);
          final client = _SettingsClient(<String, Map<String, dynamic>>{});
          addTearDown(client.dispose);

          await pumpSurface(
            tester,
            client: client,
            model: _model(kind, file.path),
            backends: <ModelKind, ModelBackend>{kind: backend},
          );

          expectBareTexture();
          expect(backend.loaded, hasLength(1));
        },
      );
    }

    testWidgets(
      'didUpdateWidget swapping Spine to MMD reloads with settings/mmd, '
      'disposes Spine handle and updates placement',
      (tester) async {
        final spineBackend = RecordingModelBackend(ModelKind.spine);
        final mmdBackend = RecordingModelBackend(ModelKind.mmd);
        final client = _SettingsClient(<String, Map<String, dynamic>>{
          'spine': <String, dynamic>{'maxFps': 30},
          'mmd': <String, dynamic>{
            'mmdIdleAnimationEnabled': false,
            'mmdRenderScale': 2.0,
          },
          'positioning': <String, dynamic>{
            'models': <String, dynamic>{
              'hero': <String, dynamic>{'x': 1, 'y': 1, 'scale': 1},
            },
          },
        });
        addTearDown(client.dispose);
        final backends = <ModelKind, ModelBackend>{
          ModelKind.spine: spineBackend,
          ModelKind.mmd: mmdBackend,
        };

        await pumpSurface(
          tester,
          client: client,
          model: _model(ModelKind.spine, file.path),
          backends: backends,
        );
        expect(spineBackend.loaded, hasLength(1));
        expect(client.requestedSections, contains('spine'));

        // Swap kind (same asset value / model key), new placement in effect.
        client.sections['positioning'] = <String, dynamic>{
          'models': <String, dynamic>{
            'hero': <String, dynamic>{'x': 33, 'y': -7, 'scale': 2.0},
          },
        };
        await pumpSurface(
          tester,
          client: client,
          model: _model(ModelKind.mmd, file.path),
          backends: backends,
        );

        expect(client.requestedSections, contains('mmd'));
        expect(mmdBackend.loaded, hasLength(1));
        expect(mmdBackend.lastLoadOptions, <String, dynamic>{
          'mmdIdleAnimationEnabled': false,
          'mmdRenderScale': 2.0,
        });
        expect(spineBackend.disposed, hasLength(1));
        expect(hasTransformAtX(tester, 33), isTrue);
      },
    );

    testWidgets(
      'settingsChanged for unrelated sections triggers zero setOptions calls',
      (tester) async {
        final backend = RecordingModelBackend(ModelKind.mmd);
        final client = _SettingsClient(<String, Map<String, dynamic>>{
          'mmd': <String, dynamic>{'mmdRenderScale': 1.5},
        });
        addTearDown(client.dispose);

        await pumpSurface(
          tester,
          client: client,
          model: _model(ModelKind.mmd, file.path),
          backends: <ModelKind, ModelBackend>{ModelKind.mmd: backend},
        );
        expect(backend.optionsUpdates, isEmpty);

        for (final section in <String>['theme', 'chat']) {
          client.emitEvent(
            GatewayEventFrame(
              topic: EventTopic.settingsChanged,
              rawTopic: 'settings.changed',
              data: <String, dynamic>{'section': section},
            ),
          );
          await settle(tester);
        }

        expect(backend.optionsUpdates, isEmpty);
      },
    );

    testWidgets(
      'settingsChanged for mmd live-forwards updated options',
      (tester) async {
        final backend = RecordingModelBackend(ModelKind.mmd);
        final client = _SettingsClient(<String, Map<String, dynamic>>{
          'mmd': <String, dynamic>{'mmdRenderScale': 1.0},
        });
        addTearDown(client.dispose);

        await pumpSurface(
          tester,
          client: client,
          model: _model(ModelKind.mmd, file.path),
          backends: <ModelKind, ModelBackend>{ModelKind.mmd: backend},
        );

        client.sections['mmd'] = <String, dynamic>{
          'mmdRenderScale': 3.0,
          'mmdIdleAnimationEnabled': false,
        };
        client.emitEvent(
          const GatewayEventFrame(
            topic: EventTopic.settingsChanged,
            rawTopic: 'settings.changed',
            data: <String, dynamic>{'section': 'mmd'},
          ),
        );
        await settle(tester);

        expect(backend.optionsUpdates, hasLength(1));
        expect(backend.optionsUpdates.single, <String, dynamic>{
          'mmdIdleAnimationEnabled': false,
          'mmdRenderScale': 3.0,
        });
      },
    );

    testWidgets(
      'settingsChanged for live2d live-forwards updated options',
      (tester) async {
        final backend = RecordingModelBackend(ModelKind.live2d);
        final client = _SettingsClient(<String, Map<String, dynamic>>{
          'live2d': <String, dynamic>{'live2dMaxFps': 30},
        });
        addTearDown(client.dispose);

        await pumpSurface(
          tester,
          client: client,
          model: _model(ModelKind.live2d, file.path),
          backends: <ModelKind, ModelBackend>{ModelKind.live2d: backend},
        );

        client.sections['live2d'] = <String, dynamic>{
          'live2dMaxFps': 90,
          'live2dFollowSpeed': 0.9,
        };
        client.emitEvent(
          const GatewayEventFrame(
            topic: EventTopic.settingsChanged,
            rawTopic: 'settings.changed',
            data: <String, dynamic>{'section': 'live2d'},
          ),
        );
        await settle(tester);

        expect(backend.optionsUpdates, hasLength(1));
        expect(backend.optionsUpdates.single['live2dMaxFps'], 90);
        expect(backend.optionsUpdates.single['live2dFollowSpeed'], 0.9);
      },
    );

    testWidgets(
      'StageRenderState.paused stops ambient ticks; unpausing resumes monotonically',
      (tester) async {
        final backend = RecordingModelBackend(ModelKind.vrm);
        final render = StageRenderState();
        addTearDown(render.dispose);
        final client = _SettingsClient(<String, Map<String, dynamic>>{});
        addTearDown(client.dispose);

        await pumpSurface(
          tester,
          client: client,
          model: _model(ModelKind.vrm, file.path),
          backends: <ModelKind, ModelBackend>{ModelKind.vrm: backend},
          render: render,
        );

        for (var i = 0; i < 4; i++) {
          await tester.pump(const Duration(milliseconds: 50));
        }
        expect(backend.ambientPhases, isNotEmpty);
        final elapsedBeforePause = render.ambientElapsed;
        final countBeforePause = backend.ambientPhases.length;

        render.setPaused(true);
        await tester.pump();
        await tester.pump(const Duration(seconds: 5));
        expect(backend.ambientPhases, hasLength(countBeforePause));
        expect(render.ambientElapsed, elapsedBeforePause);

        render.setPaused(false);
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 50));
        expect(
          backend.ambientPhases.length,
          greaterThan(countBeforePause),
        );
        expect(
          render.ambientElapsed,
          greaterThan(elapsedBeforePause),
        );
      },
    );
  });
}
