// SPDX-License-Identifier: MIT

// W237: ModelStageRuntime branches missed by stage_runtime_test.dart:
// setOnChanged (swap/null), ModelKind.none load, generation check after
// resolve, and the not-ready guards of every sink (lipSync/emotion/ambient/
// setOptions), including that rejected frames consume no sequence state.

import 'dart:async';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/model_stage_runtime.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/ui/model_stage.dart';

DisplayModel _vrm(String path) => DisplayModel(
  kind: ModelKind.vrm,
  asset: ModelAssetRef(kind: ModelKind.vrm, source: 'file', value: path),
);

StageExpressionCue _cue(int seq, [String tag = 'happy']) => StageExpressionCue(
  tag: tag,
  kind: 'emotion',
  intensity: 0.8,
  actorId: 'pet-1',
  seq: seq,
  tsMs: 1000 + seq,
);

LipSyncRmsData _frame(int seq, {double level = 0.5, String actor = 'pet-1'}) =>
    LipSyncRmsData(actorId: actor, level: level, seq: seq, tsMs: 2000 + seq);

/// Resolver whose result is released by the test, so a load can be
/// superseded while it is still resolving.
class _GatedResolver extends ModelAssetResolver {
  _GatedResolver({required Directory dir}) : super(cacheDirectory: dir);

  final Completer<void> entered = Completer<void>();
  final Completer<void> gate = Completer<void>();
  bool throwOnRelease = false;
  late ResolvedModelAsset asset;

  @override
  Future<ResolvedModelAsset> resolve(DisplayModel model) async {
    if (!entered.isCompleted) entered.complete();
    await gate.future;
    if (throwOnRelease) throw StateError('resolver boom');
    return asset;
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  late Directory temp;
  late File assetFile;
  late RecordingModelBackend backend;
  late List<ModelStageSnapshot> snapshots;
  late ModelStageRuntime runtime;

  ModelStageRuntime makeRuntime({
    ModelAssetResolver? resolver,
    ModelBackendRegistry? backends,
    void Function(ModelStageSnapshot)? onChanged,
  }) => ModelStageRuntime(
    resolver: resolver ?? ModelAssetResolver(cacheDirectory: temp),
    backends:
        backends ??
        ModelBackendRegistry(<ModelKind, ModelBackend>{ModelKind.vrm: backend}),
    onChanged: onChanged ?? snapshots.add,
  );

  setUp(() async {
    temp = await Directory.systemTemp.createTemp('w237-runtime-');
    assetFile = File('${temp.path}/model.vrm')
      ..writeAsBytesSync(<int>[1, 2, 3]);
    backend = RecordingModelBackend(ModelKind.vrm);
    snapshots = <ModelStageSnapshot>[];
    runtime = makeRuntime();
  });

  tearDown(() async {
    await runtime.dispose();
    await backend.progressController.close();
    if (await temp.exists()) await temp.delete(recursive: true);
  });

  test('fresh runtime starts at none with zeroed sinks', () {
    expect(runtime.snapshot.status, ModelStageStatus.none);
    expect(runtime.snapshot.isReady, isFalse);
    expect(runtime.snapshot.handle, isNull);
    expect(runtime.snapshot.asset, isNull);
    expect(runtime.snapshot.error, isNull);
    expect(runtime.snapshot.lipSyncWeight, 0);
    expect(runtime.snapshot.emotion, isNull);
    expect(runtime.snapshot.ambientElapsed, Duration.zero);
    expect(snapshots, isEmpty);
  });

  test('setOnChanged installs, replaces, and nulls the callback', () async {
    final first = <ModelStageSnapshot>[];
    final second = <ModelStageSnapshot>[];
    // Default runtime was built with snapshots.add; swapping must detach it.
    runtime.setOnChanged(first.add);
    await runtime.load(DisplayModel.none);
    expect(first.map((s) => s.status), <ModelStageStatus>[
      ModelStageStatus.none,
    ]);
    expect(snapshots, isEmpty);

    runtime.setOnChanged(second.add);
    await runtime.load(_vrm(assetFile.path));
    expect(second.map((s) => s.status), <ModelStageStatus>[
      ModelStageStatus.resolving,
      ModelStageStatus.loading,
      ModelStageStatus.ready,
    ]);
    expect(first, hasLength(1), reason: 'replaced callback must go silent');

    runtime.setOnChanged(null);
    await runtime.clear();
    expect(second, hasLength(3), reason: 'nulled callback must go silent');
    expect(runtime.snapshot.status, ModelStageStatus.none);
  });

  test(
    'loading ModelKind.none disposes the old handle, no resolving/backend',
    () async {
      await runtime.load(_vrm(assetFile.path));
      snapshots.clear();

      await runtime.load(DisplayModel.none);

      expect(snapshots.map((s) => s.status), <ModelStageStatus>[
        ModelStageStatus.none,
      ]);
      expect(backend.disposed, hasLength(1));
      expect(
        backend.loaded,
        hasLength(1),
        reason: 'none must not reach a backend',
      );
      expect(runtime.snapshot.handle, isNull);
      expect(runtime.snapshot.asset, isNull);
    },
  );

  test('superseded during resolve: late asset never reaches backend', () async {
    final resolver = _GatedResolver(dir: temp)
      ..asset = ResolvedModelAsset(
        path: assetFile.path,
        source: 'file',
        originalValue: assetFile.path,
        fingerprint: 'fp',
        byteLength: 3,
      );
    final gated = makeRuntime(resolver: resolver);
    addTearDown(() async {
      await gated.dispose();
    });

    final pending = gated.load(_vrm(assetFile.path));
    await resolver.entered.future;
    await gated.load(DisplayModel.none);
    resolver.gate.complete();
    await pending;

    expect(backend.loaded, isEmpty);
    expect(backend.disposed, isEmpty);
    expect(gated.snapshot.status, ModelStageStatus.none);
    expect(snapshots.map((s) => s.status), <ModelStageStatus>[
      ModelStageStatus.resolving,
      ModelStageStatus.none,
    ], reason: 'stale resolve must not publish loading/ready');
  });

  test('superseded resolver error does not publish failed', () async {
    final resolver = _GatedResolver(dir: temp)..throwOnRelease = true;
    final gated = makeRuntime(resolver: resolver);
    addTearDown(gated.dispose);

    final pending = gated.load(_vrm(assetFile.path));
    await resolver.entered.future;
    await gated.load(DisplayModel.none);
    resolver.gate.complete();
    await pending;

    expect(gated.snapshot.status, ModelStageStatus.none);
    expect(gated.snapshot.error, isNull);
    expect(
      snapshots.map((s) => s.status),
      isNot(contains(ModelStageStatus.failed)),
    );
  });

  test(
    'sinks before ready are no-ops and consume no seq/elapsed state',
    () async {
      // Nothing loaded yet: every sink must drop silently.
      await runtime.lipSync(_frame(5));
      await runtime.emotion(_cue(5));
      await runtime.ambient(0.9, elapsed: const Duration(milliseconds: 100));
      await runtime.setOptions(<String, dynamic>{'scale': 2});

      expect(backend.lipSyncWeights, isEmpty);
      expect(backend.emotions, isEmpty);
      expect(backend.ambientPhases, isEmpty);
      expect(backend.optionsUpdates, isEmpty);
      expect(runtime.snapshot.status, ModelStageStatus.none);

      await runtime.load(_vrm(assetFile.path));

      // Same seq/elapsed values are accepted now: they were not consumed above.
      await runtime.lipSync(_frame(5));
      await runtime.emotion(_cue(5));
      await runtime.ambient(0.25, elapsed: const Duration(milliseconds: 16));
      expect(backend.lipSyncWeights, hasLength(1));
      expect(backend.emotions, hasLength(1));
      expect(backend.ambientPhases, <double>[0.25]);
    },
  );

  test('sinks during gated load (loading, handle null) are dropped', () async {
    final entered = Completer<void>();
    final gate = Completer<void>();
    backend.onLoad = (_) async {
      if (!entered.isCompleted) entered.complete();
      await gate.future;
    };
    final pending = runtime.load(_vrm(assetFile.path));
    await entered.future;
    expect(runtime.snapshot.status, ModelStageStatus.loading);

    await runtime.lipSync(_frame(1));
    await runtime.emotion(_cue(1));
    await runtime.ambient(0.5, elapsed: const Duration(milliseconds: 16));
    await runtime.setOptions(<String, dynamic>{'x': 1});

    gate.complete();
    await pending;
    expect(runtime.snapshot.status, ModelStageStatus.ready);
    expect(backend.lipSyncWeights, isEmpty);
    expect(backend.emotions, isEmpty);
    expect(backend.ambientPhases, isEmpty);
    expect(backend.optionsUpdates, isEmpty);

    // Dropped frames consumed nothing: seq 1 works once ready.
    await runtime.lipSync(_frame(1));
    await runtime.emotion(_cue(1));
    expect(backend.lipSyncWeights, hasLength(1));
    expect(backend.emotions, hasLength(1));
  });

  test('sinks after clear are no-ops again', () async {
    await runtime.load(_vrm(assetFile.path));
    await runtime.clear();
    snapshots.clear();

    await runtime.lipSync(_frame(9));
    await runtime.emotion(_cue(9));
    await runtime.ambient(0.5, elapsed: const Duration(seconds: 1));
    await runtime.setOptions(<String, dynamic>{'x': 1});

    expect(backend.lipSyncWeights, isEmpty);
    expect(backend.emotions, isEmpty);
    expect(backend.ambientPhases, isEmpty);
    expect(backend.optionsUpdates, isEmpty);
    expect(snapshots, isEmpty, reason: 'dropped sinks must not publish');
    expect(runtime.snapshot.status, ModelStageStatus.none);
  });

  test(
    'ambient: same phase with larger elapsed is dropped, elapsed not consumed',
    () async {
      await runtime.load(_vrm(assetFile.path));

      await runtime.ambient(0.25, elapsed: const Duration(milliseconds: 16));
      // Phase unchanged: dropped even though elapsed advanced.
      await runtime.ambient(0.25, elapsed: const Duration(milliseconds: 32));
      expect(backend.ambientPhases, <double>[0.25]);
      expect(runtime.snapshot.ambientElapsed, const Duration(milliseconds: 16));

      // Elapsed 24 > consumed 16, so a changed phase at 24ms is accepted.
      await runtime.ambient(0.5, elapsed: const Duration(milliseconds: 24));
      expect(backend.ambientPhases, <double>[0.25, 0.5]);
      expect(runtime.snapshot.ambientElapsed, const Duration(milliseconds: 24));

      // Non-advancing elapsed is dropped even for a new phase.
      await runtime.ambient(0.75, elapsed: const Duration(milliseconds: 24));
      await runtime.ambient(0.75, elapsed: const Duration(milliseconds: 8));
      expect(backend.ambientPhases, <double>[0.25, 0.5]);
    },
  );

  test('wrong-actor lipSync does not consume its seq', () async {
    await runtime.load(_vrm(assetFile.path));

    await runtime.lipSync(_frame(7, actor: 'other'), actorId: 'pet-1');
    expect(backend.lipSyncWeights, isEmpty);

    await runtime.lipSync(_frame(7), actorId: 'pet-1');
    expect(backend.lipSyncWeights, hasLength(1));

    // Equal seq is stale; the next seq works.
    await runtime.lipSync(_frame(7, level: 1));
    await runtime.lipSync(_frame(8, level: 0.4));
    expect(backend.lipSyncWeights, hasLength(2));
    expect(runtime.snapshot.lipSyncWeight, backend.lipSyncWeights.last);
  });

  test('switching actors resets lipSync and emotion sequence gates', () async {
    await runtime.load(_vrm(assetFile.path));

    await runtime.lipSync(_frame(42, actor: 'pet-1'), actorId: 'pet-1');
    await runtime.emotion(_cue(42, 'happy'));
    expect(backend.lipSyncWeights, hasLength(1));
    expect(backend.emotions, hasLength(1));

    // Actor switch to pet-2: low seq 1 must be accepted immediately.
    await runtime.lipSync(_frame(1, actor: 'pet-2'), actorId: 'pet-2');
    expect(backend.lipSyncWeights, hasLength(2));

    // Replay for the same new actor is still dropped.
    await runtime.lipSync(_frame(1, actor: 'pet-2'), actorId: 'pet-2');
    expect(backend.lipSyncWeights, hasLength(2));

    const pet2Cue = StageExpressionCue(
      tag: 'sad',
      kind: 'emotion',
      intensity: 0.7,
      actorId: 'pet-2',
      seq: 1,
      tsMs: 2001,
    );
    await runtime.emotion(pet2Cue);
    expect(backend.emotions, hasLength(2));
    expect(backend.emotions.last.tag, 'sad');

    // Replay for pet-2 is dropped.
    await runtime.emotion(pet2Cue);
    expect(backend.emotions, hasLength(2));

    // Switching back to pet-1 also re-bases sequence numbers.
    await runtime.lipSync(_frame(1, actor: 'pet-1'), actorId: 'pet-1');
    await runtime.emotion(_cue(1, 'surprised'));
    expect(backend.lipSyncWeights, hasLength(3));
    expect(backend.emotions, hasLength(3));
    expect(backend.emotions.last.tag, 'surprised');
  });

  test(
    'load options forwarded verbatim; setOptions only while ready',
    () async {
      final opts = <String, dynamic>{'scale': 1.5, 'flipX': true};
      await runtime.load(_vrm(assetFile.path), options: opts);
      expect(backend.lastLoadOptions, same(opts));

      final update = <String, dynamic>{'scale': 2.0};
      await runtime.setOptions(update);
      expect(backend.optionsUpdates, hasLength(1));
      expect(backend.optionsUpdates.single, same(update));

      await runtime.clear();
      await runtime.setOptions(<String, dynamic>{'scale': 3.0});
      expect(
        backend.optionsUpdates,
        hasLength(1),
        reason: 'cleared runtime must not forward',
      );
    },
  );

  test(
    'backend throw publishes failed with the original error, then recovers',
    () async {
      backend.onLoad = (_) async => throw StateError('native boom');
      await runtime.load(_vrm(assetFile.path));

      expect(snapshots.map((s) => s.status), <ModelStageStatus>[
        ModelStageStatus.resolving,
        ModelStageStatus.loading,
        ModelStageStatus.failed,
      ]);
      expect(runtime.snapshot.error, isA<StateError>());
      expect((runtime.snapshot.error as StateError).message, 'native boom');
      expect(runtime.snapshot.handle, isNull);
      expect(backend.loaded, isEmpty);

      backend.onLoad = null;
      snapshots.clear();
      await runtime.load(_vrm(assetFile.path));
      expect(runtime.snapshot.status, ModelStageStatus.ready);
      expect(runtime.snapshot.error, isNull);
    },
  );

  test(
    'unregistered kind fails as unknown-kind after loading snapshot',
    () async {
      final empty = makeRuntime(
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{}),
        onChanged: snapshots.add,
      );
      addTearDown(empty.dispose);
      final vrm = DisplayModel(
        kind: ModelKind.vrm,
        asset: ModelAssetRef(
          kind: ModelKind.vrm,
          source: 'file',
          value: assetFile.path,
        ),
      );
      await empty.load(vrm);

      expect(snapshots.map((s) => s.status), <ModelStageStatus>[
        ModelStageStatus.resolving,
        ModelStageStatus.loading,
        ModelStageStatus.failed,
      ]);
      final error = empty.snapshot.error;
      expect(error, isA<ModelBackendException>());
      expect((error as ModelBackendException).code, 'unknown-kind');
      expect(error.message, contains('vrm'));
      expect(empty.snapshot.handle, isNull);
    },
  );

  test(
    'lipSync preserves emotion and emotion preserves lipSyncWeight',
    () async {
      await runtime.load(_vrm(assetFile.path));
      final cue = _cue(3);
      await runtime.emotion(cue);
      await runtime.lipSync(_frame(3, level: 0.6));

      expect(runtime.snapshot.emotion, cue);
      expect(runtime.snapshot.lipSyncWeight, 0.6);
      expect(runtime.snapshot.asset, isNotNull);
      expect(runtime.snapshot.handle, isNotNull);

      final cue2 = _cue(4, 'sad');
      await runtime.emotion(cue2);
      expect(runtime.snapshot.emotion, cue2);
      expect(runtime.snapshot.lipSyncWeight, 0.6);
    },
  );

  test('dispose clears like clear and is idempotent', () async {
    await runtime.load(_vrm(assetFile.path));
    await runtime.dispose();
    expect(runtime.snapshot.status, ModelStageStatus.none);
    expect(backend.disposed, hasLength(1));

    await runtime.dispose();
    expect(
      backend.disposed,
      hasLength(1),
      reason: 'second dispose must not re-dispose',
    );

    await runtime.lipSync(_frame(1));
    expect(backend.lipSyncWeights, isEmpty);
  });
}
