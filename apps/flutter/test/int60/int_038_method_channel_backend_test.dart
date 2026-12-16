// SPDX-License-Identifier: MIT

// Deterministic integration tests for MethodChannelModelBackend and
// NativeModelSurface: load/resize/cue/dispose wire calls,
// PlatformException / MissingPluginException handling, and widget lifecycle
// cleanup. No GPU, no daemon, no native renderer; the method channel is
// mocked through TestDefaultBinaryMessengerBinding.

import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/native_model_surface.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/speech/viseme_analyzer.dart';
import 'package:anima_control/ui/model_stage.dart';

import '../support/fakes.dart';

const _channelName = 'org.moeru.airi/anima/model/vrm';
const _asset = ResolvedModelAsset(
  path: '/models/int038.vrm',
  source: 'file',
  originalValue: '/models/int038.vrm',
  fingerprint: 'int038',
  byteLength: 3,
);

DisplayModel _vrmModel([String path = '/models/int038.vrm']) => DisplayModel(
  kind: ModelKind.vrm,
  asset: ModelAssetRef(kind: ModelKind.vrm, source: 'file', value: path),
);

StageExpressionCue _cue({
  String tag = 'happy',
  String kind = 'emotion',
  double intensity = 0.8,
  String actorId = 'pet-1',
  int seq = 1,
  int tsMs = 1700000000200,
}) =>
    StageExpressionCue(
      tag: tag,
      kind: kind,
      intensity: intensity,
      actorId: actorId,
      seq: seq,
      tsMs: tsMs,
    );

GatewayEventFrame _emotionTagEvent({
  String tag = 'happy',
  String kind = 'emotion',
  num intensity = 0.8,
  String actorId = 'pet-1',
  int seq = 1,
  int tsMs = 1700000000200,
}) =>
    GatewayEventFrame(
      topic: EventTopic.emotionTag,
      rawTopic: 'emotion.tag',
      data: <String, dynamic>{
        'tag': tag,
        'kind': kind,
        'intensity': intensity,
        'actor_id': actorId,
        'seq': seq,
        'ts_ms': tsMs,
      },
    );

Widget _surface({
  required FakeChatClient client,
  required ModelBackendRegistry registry,
  required ModelAssetResolver resolver,
  required DisplayModel model,
  Stream<LipSyncRmsData>? frames,
  String? actorId,
  StageRenderState? render,
  void Function(ModelStageStatus)? onStatus,
}) =>
    MaterialApp(
      home: Scaffold(
        body: NativeModelSurface(
          client: client,
          model: model,
          backends: registry,
          resolver: resolver,
          frames: frames,
          actorId: actorId,
          render: render,
          onStatus: onStatus,
        ),
      ),
    );

Future<void> _pumpSurface(WidgetTester tester, Widget widget) async {
  await tester.pumpWidget(widget);
  for (var i = 0; i < 10; i++) {
    await tester.pump(const Duration(milliseconds: 10));
  }
}

class _FixedResolver extends ModelAssetResolver {
  _FixedResolver(this.path) : super(cacheDirectory: Directory.systemTemp);
  final String path;
  @override
  Future<ResolvedModelAsset> resolve(DisplayModel model) async =>
      ResolvedModelAsset(
        path: path,
        source: 'file',
        originalValue: path,
        fingerprint: 'int038-fixed',
        byteLength: 3,
      );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late TestDefaultBinaryMessenger messenger;
  final channels = <MethodChannel>[];

  /// Builds a backend whose channel records every outgoing call in [calls].
  MethodChannelModelBackend backendFor(
    List<MethodCall> calls,
    Future<dynamic> Function(MethodCall call)? handler,
  ) {
    const channel = MethodChannel(_channelName);
    channels.add(channel);
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call);
      if (handler != null) return handler(call);
      if (call.method == 'load') {
        return <String, dynamic>{'handle': 'h', 'textureId': 9};
      }
      return null;
    });
    return MethodChannelModelBackend(ModelKind.vrm, _channelName, channel: channel);
  }

  setUp(() {
    messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  });

  tearDown(() {
    for (final channel in channels) {
      messenger.setMockMethodCallHandler(channel, null);
      channel.setMethodCallHandler(null);
    }
    channels.clear();
  });

  // ---- MethodChannelModelBackend wire calls ----

  test('1. load sends path/source and returns handle + textureId', () async {
    final calls = <MethodCall>[];
    final backend = backendFor(calls, (call) async {
      expect(call.method, 'load');
      return <String, dynamic>{'handle': 'h-load', 'textureId': 11};
    });

    final handle = await backend.load(_asset);

    expect(handle.id, 'h-load');
    expect(handle.textureId, 11);
    expect(calls.last.method, 'load');
    final args = calls.last.arguments as Map<dynamic, dynamic>;
    expect(args['path'], '/models/int038.vrm');
    expect(args['source'], 'file');
    expect(args.containsKey('optionsJson'), isFalse);
  });

  test('2. load with options forwards optionsJson and maxFps', () async {
    final calls = <MethodCall>[];
    final backend = backendFor(calls, (call) async {
      expect(call.method, 'load');
      return <String, dynamic>{'handle': 'h-opt', 'textureId': 12};
    });

    await backend.load(
      _asset,
      options: <String, dynamic>{'maxFps': 30, 'renderScale': 2.0},
    );

    final args = calls.last.arguments as Map<dynamic, dynamic>;
    expect(args['optionsJson'], '{"maxFps":30,"renderScale":2.0}');
    expect(args['maxFps'], 30);
  });

  test('3. setLipSync forwards handle and weight', () async {
    final calls = <MethodCall>[];
    final backend = backendFor(calls, (call) async => null);
    const handle = NativeModelHandle('h-lip', textureId: 3);

    await backend.setLipSync(handle, 0.42);

    expect(calls.last.method, 'setLipSync');
    final args = calls.last.arguments as Map<dynamic, dynamic>;
    expect(args['handle'], 'h-lip');
    expect(args['weight'], 0.42);
  });

  test('4. setEmotion forwards all cue fields', () async {
    final calls = <MethodCall>[];
    final backend = backendFor(calls, (call) async => null);
    const handle = NativeModelHandle('h-emotion', textureId: 4);

    await backend.setEmotion(handle, _cue(tag: 'surprised', seq: 7));

    expect(calls.last.method, 'setEmotion');
    final args = calls.last.arguments as Map<dynamic, dynamic>;
    expect(args['handle'], 'h-emotion');
    expect(args['tag'], 'surprised');
    expect(args['kind'], 'emotion');
    expect(args['intensity'], 0.8);
    expect(args['seq'], 7);
    expect(args['tsMs'], 1700000000200);
  });

  test('5. dispose sends dispose and invalid-handle is idempotent', () async {
    final calls = <MethodCall>[];
    final backend = backendFor(calls, (call) async {
      expect(call.method, 'dispose');
      throw PlatformException(code: 'invalid-handle', message: 'gone');
    });
    const handle = NativeModelHandle('h-dispose', textureId: 5);

    await expectLater(backend.dispose(handle), completes);
    expect(calls.last.method, 'dispose');
  });

  // ---- PlatformException / MissingPluginException handling ----

  test('6. MissingPluginException on load becomes runtime-unavailable', () async {
    final backend = backendFor(<MethodCall>[], (call) async {
      throw MissingPluginException('no plugin');
    });

    await expectLater(
      backend.load(_asset),
      throwsA(
        isA<ModelBackendException>().having(
          (e) => e.code,
          'code',
          'runtime-unavailable',
        ),
      ),
    );
  });

  test('7. PlatformException on setLipSync becomes ModelBackendException', () async {
    final calls = <MethodCall>[];
    final backend = backendFor(calls, (call) async {
      throw PlatformException(code: 'native-boom', message: 'boom');
    });
    const handle = NativeModelHandle('h-lip-pe', textureId: 6);

    await expectLater(
      backend.setLipSync(handle, 0.5),
      throwsA(isA<ModelBackendException>()),
    );
    expect(calls.last.method, 'setLipSync');
  });

  test('8. setVisemes MissingPluginException falls back to setLipSync', () async {
    final calls = <MethodCall>[];
    final backend = backendFor(calls, (call) async {
      if (call.method == 'setVisemes') throw MissingPluginException('no visemes');
      return null;
    });
    const handle = NativeModelHandle('h-viseme', textureId: 7);
    final visemes = VisemeWeights(aa: 0.1, oh: 0.9);

    await backend.setVisemes(handle, visemes);

    expect(calls.map((c) => c.method), <String>['setVisemes', 'setLipSync']);
    final lip = calls.last.arguments as Map<dynamic, dynamic>;
    expect(lip['handle'], 'h-viseme');
    expect(lip['weight'], 0.9);
  });

  test('9. malformed load reply (no texture) throws invalid-texture', () async {
    final backend = backendFor(<MethodCall>[], (call) async => <String, dynamic>{'handle': 'h-1'});

    await expectLater(
      backend.load(_asset),
      throwsA(
        isA<ModelBackendException>().having(
          (e) => e.code,
          'code',
          'invalid-texture',
        ),
      ),
    );
  });

  // ---- NativeModelSurface widget lifecycle ----

  testWidgets(
    '10. load reaches ready and the backend receives the load call',
    (WidgetTester tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final backend = RecordingModelBackend(ModelKind.vrm);
      final registry = ModelBackendRegistry(<ModelKind, ModelBackend>{
        ModelKind.vrm: backend,
      });
      final resolver = _FixedResolver('/models/int038.vrm');
      final statuses = <ModelStageStatus>[];

      await _pumpSurface(
        tester,
        _surface(
          client: client,
          registry: registry,
          resolver: resolver,
          model: _vrmModel(),
          onStatus: (status) => statuses.add(status),
        ),
      );

      expect(backend.loaded, hasLength(1));
      expect(statuses, contains(ModelStageStatus.ready));
      expect(find.byType(Texture), findsOneWidget);
    },
  );

  testWidgets(
    '11. daemon emotion tag cue reaches the backend setEmotion',
    (WidgetTester tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final backend = RecordingModelBackend(ModelKind.vrm);
      final registry = ModelBackendRegistry(<ModelKind, ModelBackend>{
        ModelKind.vrm: backend,
      });
      final resolver = _FixedResolver('/models/int038.vrm');

      await _pumpSurface(
        tester,
        _surface(
          client: client,
          registry: registry,
          resolver: resolver,
          model: _vrmModel(),
        ),
      );

      expect(backend.loaded, hasLength(1));

      client.emitEvent(_emotionTagEvent(tag: 'angry', seq: 3));
      for (var i = 0; i < 6; i++) {
        await tester.pump(const Duration(milliseconds: 10));
      }

      expect(backend.emotions, hasLength(1));
      expect(backend.emotions.single.tag, 'angry');
      expect(backend.emotions.single.seq, 3);
    },
  );

  testWidgets(
    '12. dispose cleans up the backend handle and subscriptions',
    (WidgetTester tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final backend = RecordingModelBackend(ModelKind.vrm);
      final registry = ModelBackendRegistry(<ModelKind, ModelBackend>{
        ModelKind.vrm: backend,
      });
      final resolver = _FixedResolver('/models/int038.vrm');
      final frames = StreamController<LipSyncRmsData>.broadcast();
      addTearDown(frames.close);

      await _pumpSurface(
        tester,
        _surface(
          client: client,
          registry: registry,
          resolver: resolver,
          model: _vrmModel(),
          frames: frames.stream,
        ),
      );

      expect(backend.loaded, hasLength(1));
      expect(backend.disposed, isEmpty);

      await tester.pumpWidget(const SizedBox.shrink());

      expect(backend.disposed, hasLength(1));
      expect(backend.disposed.single.id, isNotEmpty);
    },
  );

  testWidgets(
    '13. PlatformException during load transitions to failed with typed error',
    (WidgetTester tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final backend = RecordingModelBackend(ModelKind.vrm);
      backend.onLoad = (_) async {
        throw PlatformException(code: 'native-boom', message: 'boom');
      };
      final registry = ModelBackendRegistry(<ModelKind, ModelBackend>{
        ModelKind.vrm: backend,
      });
      final resolver = _FixedResolver('/models/int038.vrm');
      final statuses = <ModelStageStatus>[];

      await _pumpSurface(
        tester,
        _surface(
          client: client,
          registry: registry,
          resolver: resolver,
          model: _vrmModel(),
          onStatus: (status) => statuses.add(status),
        ),
      );

      expect(statuses, contains(ModelStageStatus.failed));
      expect(find.byIcon(Icons.error_outline), findsOneWidget);
    },
  );
}
