// SPDX-License-Identifier: MIT
import 'dart:async';
import 'dart:io';

import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/model_stage_runtime.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/ui/model_stage.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

class _LegacyBackend extends ModelBackend {
  @override
  ModelKind get kind => ModelKind.vrm;
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = MethodChannel('b3/named-motion');
  const handle = NativeModelHandle('41', textureId: 7);
  late MethodChannelModelBackend backend;
  late List<MethodCall> calls;
  String? failure;
  Completer<void>? motionGate;
  Completer<void>? motionEntered;
  Completer<void>? emotionGate;
  Completer<void>? emotionEntered;

  setUp(() {
    failure = null;
    motionGate = null;
    motionEntered = null;
    emotionGate = null;
    emotionEntered = null;
    calls = [];
    backend = MethodChannelModelBackend(
      ModelKind.vrm,
      channel.name,
      channel: channel,
    );
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
          calls.add(call);
          if (call.method == 'load') return {'handle': '41', 'textureId': 7};
          if (failure != null) {
            throw PlatformException(code: failure!, message: 'motion rejected');
          }
          if (call.method == 'playMotion') {
            motionEntered?.complete();
            await motionGate?.future;
          }
          if (call.method == 'setEmotion') {
            emotionEntered?.complete();
            await emotionGate?.future;
          }
          return null;
        });
  });
  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null);
  });

  test('motion options retain auto loop and explicit zero fade/speed on the channel', () async {
    await backend.loadMotion(handle, 'custom-vrma:dance', '/local/dance.vrma');
    await backend.playMotion(handle, 'custom-vrma:dance#loop');
    await backend.playMotion(
      handle,
      'dance',
      loop: false,
      crossfadeSeconds: 0,
      timeScale: 0,
    );
    await backend.playMotion(
      handle,
      'dance',
      loop: true,
      crossfadeSeconds: 0.7,
      timeScale: 2,
    );
    await backend.stopMotion(handle);
    await backend.stopMotion(handle, fadeSeconds: 0);
    expect(calls.map((call) => call.method), [
      'loadMotion',
      'playMotion',
      'playMotion',
      'playMotion',
      'stopMotion',
      'stopMotion',
    ]);
    expect(calls[0].arguments, {
      'handle': '41',
      'name': 'custom-vrma:dance',
      'assetPath': '/local/dance.vrma',
    });
    expect(calls[1].arguments, {
      'handle': '41',
      'name': 'custom-vrma:dance#loop',
      'loopMode': -1,
      'crossfadeSeconds': 0.5,
      'timeScale': 1.0,
    });
    expect(calls[2].arguments, {
      'handle': '41',
      'name': 'dance',
      'loopMode': 0,
      'crossfadeSeconds': 0.0,
      'timeScale': 0.0,
    });
    expect(calls[3].arguments['loopMode'], 1);
    expect(calls[4].arguments, {'handle': '41', 'fadeSeconds': 0.3});
    expect(calls[5].arguments, {'handle': '41', 'fadeSeconds': 0.0});
  });

  test(
    'renderer defaults and nonfinite options cannot poison native animation',
    () async {
      final mmd = MethodChannelModelBackend(
        ModelKind.mmd,
        channel.name,
        channel: channel,
      );
      await mmd.playMotion(handle, 'wave');
      expect(calls.last.arguments['crossfadeSeconds'], 0.4);
      await backend.playMotion(
        handle,
        'wave',
        crossfadeSeconds: double.nan,
        timeScale: double.infinity,
      );
      expect(calls.last.arguments['crossfadeSeconds'], 0.5);
      expect(calls.last.arguments['timeScale'], 1.0);
      await backend.playMotion(
        handle,
        'wave',
        crossfadeSeconds: -1,
        timeScale: -1,
      );
      expect(calls.last.arguments['crossfadeSeconds'], 0.0);
      expect(calls.last.arguments['timeScale'], 0.0);
      await backend.playMotion(
        handle,
        'wave',
        crossfadeSeconds: 999,
        timeScale: 999,
      );
      expect(calls.last.arguments['crossfadeSeconds'], 60.0);
      expect(calls.last.arguments['timeScale'], 100.0);
      await backend.stopMotion(handle, fadeSeconds: double.infinity);
      expect(calls.last.arguments['fadeSeconds'], 0.3);
      await backend.stopMotion(handle, fadeSeconds: -1);
      expect(calls.last.arguments['fadeSeconds'], 0.0);
    },
  );

  test('old backends loudly reject unsupported motion without requiring new fake methods', () async {
    final legacy = _LegacyBackend();
    final unsupported = isA<ModelBackendException>().having(
      (error) => error.code,
      'code',
      'motion-unsupported',
    );
    await expectLater(
      legacy.loadMotion(handle, 'wave', '/wave.vrma'),
      throwsA(unsupported),
    );
    await expectLater(legacy.playMotion(handle, 'wave'), throwsA(unsupported));
    await expectLater(legacy.stopMotion(handle), throwsA(unsupported));
  });

  test(
    'format and registry failures propagate as typed native errors',
    () async {
      failure = 'loadMotion-failed';
      await expectLater(
        backend.loadMotion(handle, 'bad', '/bad.vrma'),
        throwsA(
          isA<ModelBackendException>().having(
            (error) => error.code,
            'code',
            failure,
          ),
        ),
      );
      failure = 'playMotion-failed';
      await expectLater(
        backend.playMotion(handle, 'unknown'),
        throwsA(
          isA<ModelBackendException>().having(
            (error) => error.code,
            'code',
            failure,
          ),
        ),
      );
      failure = 'stopMotion-failed';
      await expectLater(
        backend.stopMotion(handle),
        throwsA(
          isA<ModelBackendException>().having(
            (error) => error.code,
            'code',
            failure,
          ),
        ),
      );
    },
  );

  test('runtime motion cues use named body playback once and preserve emotion metadata', () async {
    final temp = await Directory.systemTemp.createTemp('b3-stage-');
    addTearDown(() => temp.delete(recursive: true));
    final file = File('${temp.path}/model.vrm')..writeAsBytesSync([1]);
    final runtime = ModelStageRuntime(
      resolver: ModelAssetResolver(cacheDirectory: temp),
      backends: ModelBackendRegistry({ModelKind.vrm: backend}),
    );
    addTearDown(runtime.dispose);
    await runtime.loadMotion('not-ready', '/wave.vrma');
    await runtime.playMotion('not-ready');
    await runtime.stopMotion();
    expect(calls, isEmpty);
    await runtime.load(
      DisplayModel(
        kind: ModelKind.vrm,
        asset: ModelAssetRef(
          kind: ModelKind.vrm,
          source: 'file',
          value: file.path,
        ),
      ),
    );
    await runtime.loadMotion('wave', '/wave.vrma');
    const motion = StageExpressionCue(
      tag: 'wave#loop',
      kind: 'motion',
      intensity: 1,
      actorId: 'a',
      seq: 1,
      tsMs: 1,
    );
    await runtime.emotion(motion);
    await runtime.emotion(motion);
    expect(calls.where((call) => call.method == 'playMotion'), hasLength(1));
    expect(calls.where((call) => call.method == 'setEmotion'), hasLength(1));
    await runtime.emotion(
      const StageExpressionCue(
        tag: 'happy',
        kind: 'emotion',
        intensity: 1,
        actorId: 'a',
        seq: 2,
        tsMs: 2,
      ),
    );
    expect(calls.where((call) => call.method == 'playMotion'), hasLength(1));
    await runtime.playMotion(
      'turn',
      loop: false,
      crossfadeSeconds: 0.1,
      timeScale: 2,
    );
    await runtime.stopMotion(fadeSeconds: 0.2);
    expect(calls.last.arguments['fadeSeconds'], 0.2);
    await runtime.clear();
    final count = calls.length;
    await runtime.playMotion('disposed');
    expect(calls.length, count);
  });

  test(
    'recording renderer retains independent motion and facial histories',
    () async {
      final temp = await Directory.systemTemp.createTemp('b3-recording-');
      addTearDown(() => temp.delete(recursive: true));
      final file = File('${temp.path}/model.vrm')..writeAsBytesSync([1]);
      final recording = RecordingModelBackend(ModelKind.vrm);
      final runtime = ModelStageRuntime(
        resolver: ModelAssetResolver(cacheDirectory: temp),
        backends: ModelBackendRegistry({ModelKind.vrm: recording}),
      );
      addTearDown(runtime.dispose);
      await runtime.load(
        DisplayModel(
          kind: ModelKind.vrm,
          asset: ModelAssetRef(
            kind: ModelKind.vrm,
            source: 'file',
            value: file.path,
          ),
        ),
      );
      await runtime.loadMotion('dance', '/dance.vrma');
      const cue = StageExpressionCue(
        tag: 'dance',
        kind: 'motion',
        intensity: 1,
        actorId: 'a',
        seq: 1,
        tsMs: 1,
      );
      await runtime.emotion(cue);
      await runtime.stopMotion();
      expect(recording.loadedMotions, [('dance', '/dance.vrma')]);
      expect(recording.motions, [('dance', null, null, 1.0)]);
      expect(recording.motionStops, [0.3]);
      expect(recording.emotions, [cue]);
    },
  );

  test(
    'late motion metadata completion cannot restore a replaced snapshot',
    () async {
      final temp = await Directory.systemTemp.createTemp('b3-metadata-');
      addTearDown(() => temp.delete(recursive: true));
      final file = File('${temp.path}/model.vrm')..writeAsBytesSync([1]);
      final runtime = ModelStageRuntime(
        resolver: ModelAssetResolver(cacheDirectory: temp),
        backends: ModelBackendRegistry({ModelKind.vrm: backend}),
      );
      addTearDown(runtime.dispose);
      await runtime.load(
        DisplayModel(
          kind: ModelKind.vrm,
          asset: ModelAssetRef(
            kind: ModelKind.vrm,
            source: 'file',
            value: file.path,
          ),
        ),
      );
      emotionGate = Completer<void>();
      emotionEntered = Completer<void>();
      final pending = runtime.emotion(
        const StageExpressionCue(
          tag: 'wave',
          kind: 'motion',
          intensity: 1,
          actorId: 'a',
          seq: 1,
          tsMs: 1,
        ),
      );
      await emotionEntered!.future;
      await runtime.clear();
      emotionGate!.complete();
      await pending;
      expect(runtime.snapshot.status, ModelStageStatus.none);
      expect(runtime.snapshot.emotion, isNull);
    },
  );

  test(
    'late motion completion cannot resurrect a cleared model snapshot',
    () async {
      final temp = await Directory.systemTemp.createTemp('b3-stage-stale-');
      addTearDown(() => temp.delete(recursive: true));
      final file = File('${temp.path}/model.vrm')..writeAsBytesSync([1]);
      final runtime = ModelStageRuntime(
        resolver: ModelAssetResolver(cacheDirectory: temp),
        backends: ModelBackendRegistry({ModelKind.vrm: backend}),
      );
      addTearDown(runtime.dispose);
      await runtime.load(
        DisplayModel(
          kind: ModelKind.vrm,
          asset: ModelAssetRef(
            kind: ModelKind.vrm,
            source: 'file',
            value: file.path,
          ),
        ),
      );
      motionGate = Completer<void>();
      motionEntered = Completer<void>();
      final pending = runtime.emotion(
        const StageExpressionCue(
          tag: 'wave',
          kind: 'motion',
          intensity: 1,
          actorId: 'a',
          seq: 1,
          tsMs: 1,
        ),
      );
      await motionEntered!.future;
      await runtime.clear();
      motionGate!.complete();
      await pending;
      expect(runtime.snapshot.status, ModelStageStatus.none);
      expect(calls.where((call) => call.method == 'setEmotion'), isEmpty);
    },
  );
}
