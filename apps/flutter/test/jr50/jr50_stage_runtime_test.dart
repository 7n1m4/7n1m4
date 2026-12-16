// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/model_stage_runtime.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/speech/viseme_analyzer.dart';
import 'package:anima_control/ui/model_stage.dart';

/// A recording fake [ModelBackend] for deterministic [ModelStageRuntime] tests.
class FakeModelBackend extends ModelBackend {
  FakeModelBackend(this.kind, {this.shouldRejectLoad = false});

  @override
  final ModelKind kind;

  /// When true, [load] throws instead of returning a handle.
  final bool shouldRejectLoad;

  int _next = 0;
  int loadCallCount = 0;
  final Map<int, Completer<NativeModelHandle>> _gates =
      <int, Completer<NativeModelHandle>>{};
  Future<void> Function(ResolvedModelAsset)? onLoad;

  final List<ResolvedModelAsset> loadedAssets = <ResolvedModelAsset>[];
  final List<NativeModelHandle> disposed = <NativeModelHandle>[];
  final List<NativeModelHandle> lipSyncHandles = <NativeModelHandle>[];
  final List<NativeModelHandle> visemeHandles = <NativeModelHandle>[];
  final List<NativeModelHandle> emotionHandles = <NativeModelHandle>[];
  final List<NativeModelHandle> motionHandles = <NativeModelHandle>[];

  @override
  Future<NativeModelHandle> load(ResolvedModelAsset asset,
      {Map<String, dynamic>? options}) async {
    final callIndex = ++loadCallCount;
    loadedAssets.add(asset);
    await onLoad?.call(asset);
    if (shouldRejectLoad) {
      throw const ModelBackendException(
        'invalid-texture',
        'textureId must be > 0',
      );
    }
    final gate = _gates[callIndex];
    if (gate != null) {
      return gate.future;
    }
    _next++;
    return NativeModelHandle('fake-${kind.name}-$_next', textureId: _next);
  }

  /// Arm the [callIndex]-th load call to return a gated future.
  void gateLoadCall(int callIndex) {
    _gates[callIndex] = Completer<NativeModelHandle>();
  }

  /// Release the gate for [callIndex] with a new handle.
  void releaseGate(int callIndex) {
    _next++;
    final gate = _gates[callIndex];
    if (gate != null) {
      gate.complete(NativeModelHandle(
        'fake-${kind.name}-$_next',
        textureId: _next,
      ));
    }
    _gates.remove(callIndex);
  }

  @override
  Future<void> setLipSync(NativeModelHandle handle, double weight) async {
    lipSyncHandles.add(handle);
  }

  @override
  Future<void> setVisemes(NativeModelHandle handle, VisemeWeights visemes) async {
    visemeHandles.add(handle);
  }

  @override
  Future<void> setEmotion(NativeModelHandle handle, StageExpressionCue cue) async {
    emotionHandles.add(handle);
  }

  @override
  Future<void> playMotion(NativeModelHandle handle, String name,
      {bool? loop, double? crossfadeSeconds, double timeScale = 1.0}) async {
    motionHandles.add(handle);
  }

  @override
  Future<void> dispose(NativeModelHandle handle) async {
    disposed.add(handle);
  }

  @override
  Stream<ModelLoadProgress> get loadProgress =>
      const Stream<ModelLoadProgress>.empty();

  @override
  Future<void> setAmbientPhase(NativeModelHandle handle, double phase) async {}

  @override
  Future<void> setOptions(NativeModelHandle handle,
      Map<String, dynamic> options) async {}

  @override
  Future<void> loadMotion(NativeModelHandle handle, String name,
      String assetPath) async {}

  @override
  Future<void> stopMotion(NativeModelHandle handle,
      {double fadeSeconds = 0.3}) async {}
}

class _FixedResolver extends ModelAssetResolver {
  _FixedResolver() : super(cacheDirectory: Directory.systemTemp);

  @override
  Future<ResolvedModelAsset> resolve(DisplayModel model) async =>
      const ResolvedModelAsset(
        path: '/fake/model.vrm',
        source: 'file',
        originalValue: '/fake/model.vrm',
        fingerprint: 'synthetic',
        byteLength: 3,
      );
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

LipSyncRmsData _frame(int seq) => LipSyncRmsData(
  actorId: 'pet-1',
  level: 0.5,
  seq: seq,
  tsMs: 1700000000200,
);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('ModelStageRuntime handle lifecycle', () {
    late FakeModelBackend backend;
    late ModelStageRuntime runtime;

    setUp(() {
      backend = FakeModelBackend(ModelKind.vrm);
      runtime = ModelStageRuntime(
        resolver: _FixedResolver(),
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: backend,
        }),
      );
    });

    tearDown(() async {
      await runtime.dispose();
    });

    test(
      '1. stale load that finishes after a newer load is discarded and its handle is disposed',
      () async {
        backend.gateLoadCall(1);
        final entered = Completer<void>();
        backend.onLoad = (_) async {
          if (!entered.isCompleted) entered.complete();
        };

        final futureA = runtime.load(_model(ModelKind.vrm, '/a.vrm'));
        await entered.future;

        final futureB = runtime.load(_model(ModelKind.vrm, '/b.vrm'));
        await futureB;

        final activeHandle = runtime.snapshot.handle;
        expect(runtime.snapshot.status, ModelStageStatus.ready);
        expect(activeHandle, isNotNull);

        backend.releaseGate(1);
        await futureA;

        expect(backend.loadedAssets, hasLength(2));
        expect(activeHandle!.id, 'fake-vrm-1');
        expect(backend.disposed.map((h) => h.id), <String>['fake-vrm-2']);
        expect(runtime.snapshot.status, ModelStageStatus.ready);
        expect(runtime.snapshot.handle, same(activeHandle));
      },
    );

    test(
      '2. clear() while a load is in flight disposes the late-arriving handle instead of activating it',
      () async {
        backend.gateLoadCall(1);
        final entered = Completer<void>();
        backend.onLoad = (_) async {
          if (!entered.isCompleted) entered.complete();
        };

        final futureA = runtime.load(_model(ModelKind.vrm, '/a.vrm'));
        await entered.future;

        await runtime.clear();
        expect(runtime.snapshot.status, ModelStageStatus.none);

        backend.releaseGate(1);
        await futureA;

        expect(backend.disposed.map((h) => h.id), <String>['fake-vrm-1']);
        expect(runtime.snapshot.status, ModelStageStatus.none);
        expect(runtime.snapshot.handle, isNull);
      },
    );

    test(
      '3. dispose() twice is idempotent and does not call backend dispose twice for the same handle',
      () async {
        await runtime.load(_model(ModelKind.vrm, '/a.vrm'));
        final handle = runtime.snapshot.handle;
        expect(handle, isNotNull);
        expect(runtime.snapshot.status, ModelStageStatus.ready);

        await runtime.dispose();
        expect(backend.disposed, hasLength(1));
        expect(backend.disposed.single, same(handle));

        await runtime.dispose();
        expect(backend.disposed, hasLength(1));
        expect(runtime.snapshot.status, ModelStageStatus.none);
      },
    );

    test(
      '4. rejecting invalid textureId <= 0 transitions to failed without leaking handle',
      () async {
        final rejecting = FakeModelBackend(ModelKind.vrm, shouldRejectLoad: true);
        final rejectingRuntime = ModelStageRuntime(
          resolver: _FixedResolver(),
          backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
            ModelKind.vrm: rejecting,
          }),
        );

        await rejectingRuntime.load(_model(ModelKind.vrm, '/a.vrm'));

        expect(rejectingRuntime.snapshot.status, ModelStageStatus.failed);
        expect(rejectingRuntime.snapshot.handle, isNull);
        expect(rejecting.disposed, isEmpty);
        expect(
          rejectingRuntime.snapshot.error,
          isA<ModelBackendException>(),
        );

        await rejectingRuntime.dispose();
      },
    );

    test(
      '5. expression / viseme / motion calls only target the active handle and no-op when unloaded',
      () async {
        // Unloaded: all calls no-op cleanly
        await runtime.emotion(_cue(1));
        await runtime.lipSync(_frame(1));
        await runtime.playMotion('wave');
        expect(backend.emotionHandles, isEmpty);
        expect(backend.lipSyncHandles, isEmpty);
        expect(backend.motionHandles, isEmpty);

        // Loaded: calls forward to the active handle
        await runtime.load(_model(ModelKind.vrm, '/a.vrm'));
        final handle = runtime.snapshot.handle!;
        expect(runtime.snapshot.handle, isNotNull);

        await runtime.emotion(_cue(1));
        await runtime.lipSync(_frame(1));
        await runtime.playMotion('wave');

        expect(backend.emotionHandles, <NativeModelHandle>[handle]);
        expect(backend.lipSyncHandles, <NativeModelHandle>[handle]);
        expect(backend.motionHandles, <NativeModelHandle>[handle]);

        // After clear: calls no-op again
        await runtime.clear();
        await runtime.emotion(_cue(2));
        await runtime.lipSync(_frame(2));
        await runtime.playMotion('wave2');
        expect(backend.emotionHandles, <NativeModelHandle>[handle]);
        expect(backend.lipSyncHandles, <NativeModelHandle>[handle]);
        expect(backend.motionHandles, <NativeModelHandle>[handle]);
      },
    );

    test(
      '6. repeated identical expression cues are handled cleanly without throwing',
      () async {
        await runtime.load(_model(ModelKind.vrm, '/a.vrm'));

        await runtime.emotion(_cue(1));
        await runtime.emotion(_cue(1)); // Same actorId + seq: dropped
        await runtime.emotion(_cue(2)); // Newer seq: forwarded

        expect(backend.emotionHandles, hasLength(2));
        expect(
          backend.emotionHandles.every((h) => h.id == 'fake-vrm-1'),
          isTrue,
        );
      },
    );
  });
}
