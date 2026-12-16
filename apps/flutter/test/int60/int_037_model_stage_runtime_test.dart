// SPDX-License-Identifier: MIT

// Deterministic integration tests for ModelStageRuntime and
// StageCapabilitiesRuntime: backend lifecycle transitions, asset resolution,
// cue dispatch & throttling, capability lookup/override behavior, and
// error/unavailable degradation. No GPU, no daemon, no model bytes on disk.

import 'dart:async';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/model_stage_runtime.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/features/stage/stage_capabilities_runtime.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/ui/model_stage.dart';

DisplayModel _vrm(String value) => DisplayModel(
  kind: ModelKind.vrm,
  asset: ModelAssetRef(kind: ModelKind.vrm, source: 'file', value: value),
);

StageExpressionCue _cue({
  String tag = 'happy',
  double intensity = 0.8,
  String actorId = 'pet-1',
  int seq = 1,
  int tsMs = 1000,
}) =>
    StageExpressionCue(
      tag: tag,
      kind: 'emotion',
      intensity: intensity,
      actorId: actorId,
      seq: seq,
      tsMs: tsMs,
    );

Map<String, dynamic> modelWith({
  List? expressionCapabilities,
  Map<String, dynamic>? vfxMappings,
  List? outfits,
}) {
  return <String, dynamic>{
    if (expressionCapabilities != null)
      'expressionCapabilities': expressionCapabilities,
    if (vfxMappings != null) 'vfxMappings': vfxMappings,
    if (outfits != null) 'outfits': outfits,
  };
}

Map<String, dynamic> outfitRow({
  required String id,
  required StageOutfitType type,
  bool defaultEnabled = false,
  Map<String, double> expressions = const {},
  List<String> meshes = const [],
}) {
  return <String, dynamic>{
    'id': id,
    'name': id,
    'type': type == StageOutfitType.overlay ? 'overlay' : 'base',
    'defaultEnabled': defaultEnabled,
    'expressions': expressions,
    'meshes': meshes,
  };
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory temp;
  late File asset;
  late RecordingModelBackend backend;
  late List<ModelStageSnapshot> snapshots;
  late ModelStageRuntime runtime;

  setUp(() async {
    temp = await Directory.systemTemp.createTemp('int037-model-stage-');
    asset = File('${temp.path}${Platform.pathSeparator}model.vrm')
      ..writeAsBytesSync(<int>[1, 2, 3]);
    backend = RecordingModelBackend(ModelKind.vrm);
    snapshots = <ModelStageSnapshot>[];
    runtime = ModelStageRuntime(
      resolver: ModelAssetResolver(cacheDirectory: temp),
      backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
        ModelKind.vrm: backend,
      }),
      onChanged: snapshots.add,
    );
  });

  tearDown(() async {
    await runtime.dispose();
    if (await temp.exists()) await temp.delete(recursive: true);
  });

  // ---------------- ModelStageRuntime ----------------

  test(
    'load publishes resolving, loading, ready and clear releases to none',
    () async {
      await runtime.load(_vrm(asset.path));

      expect(
        snapshots.map((s) => s.status),
        <ModelStageStatus>[
          ModelStageStatus.resolving,
          ModelStageStatus.loading,
          ModelStageStatus.ready,
        ],
      );
      expect(backend.loaded, hasLength(1));
      expect(backend.loaded.single.byteLength, 3);
      expect(runtime.snapshot.status, ModelStageStatus.ready);
      expect(runtime.snapshot.handle, isNotNull);

      await runtime.clear();

      expect(backend.disposed, hasLength(1));
      expect(runtime.snapshot.status, ModelStageStatus.none);
      expect(runtime.snapshot.handle, isNull);
    },
  );

  test(
    'clearing during an in-flight load disposes the late handle',
    () async {
      final entered = Completer<void>();
      final gate = Completer<void>();
      backend.onLoad = (_) async {
        if (!entered.isCompleted) entered.complete();
        await gate.future;
      };
      final pending = runtime.load(_vrm(asset.path));
      await entered.future;
      await runtime.clear();
      gate.complete();
      await pending;

      expect(backend.loaded, hasLength(1));
      expect(backend.disposed, hasLength(1));
      expect(backend.disposed.single.id, 'recording-vrm-0');
      expect(runtime.snapshot.status, ModelStageStatus.none);
      expect(runtime.snapshot.handle, isNull);
    },
  );

  test(
    'a missing local asset fails loudly and never reaches the backend',
    () async {
      await runtime.load(_vrm('${temp.path}/missing.vrm'));

      expect(runtime.snapshot.status, ModelStageStatus.failed);
      expect(runtime.snapshot.error, isA<ModelAssetException>());
      expect((runtime.snapshot.error as ModelAssetException).code,
          'missing-asset');
      expect(backend.loaded, isEmpty);
      expect(backend.disposed, isEmpty);
    },
  );

  test(
    'an unavailable backend fails loudly instead of faking a model',
    () async {
      final blocked = ModelBackendRegistry.fromRuntimes(
        supportedKinds: const <ModelKind>{},
      );
      final unavailableRuntime = ModelStageRuntime(
        resolver: ModelAssetResolver(cacheDirectory: temp),
        backends: blocked,
      );
      addTearDown(unavailableRuntime.dispose);

      await unavailableRuntime.load(_vrm(asset.path));

      expect(unavailableRuntime.snapshot.status, ModelStageStatus.failed);
      final error = unavailableRuntime.snapshot.error;
      expect(error, isA<ModelBackendException>());
      expect((error as ModelBackendException).code, 'runtime-unavailable');
      expect(
        error.toString(),
        contains('not available in this build'),
      );
    },
  );

  test(
    'lip-sync frames are smoothed and stale or other-actor frames ignored',
    () async {
      await runtime.load(_vrm(asset.path));

      await runtime.lipSync(
        const LipSyncRmsData(
          actorId: 'pet-1',
          level: 0.75,
          seq: 5,
          tsMs: 1000,
        ),
      );
      // Other actor is ignored even with a higher seq.
      await runtime.lipSync(
        const LipSyncRmsData(
          actorId: 'other',
          level: 1.0,
          seq: 6,
          tsMs: 1001,
        ),
        actorId: 'pet-1',
      );
      // Same actor, non-monotonic seq, ignored.
      await runtime.lipSync(
        const LipSyncRmsData(
          actorId: 'pet-1',
          level: 1.0,
          seq: 4,
          tsMs: 1002,
        ),
      );

      expect(backend.lipSyncWeights, hasLength(1));
      expect(backend.lipSyncWeights.single, 0.75);
      expect(runtime.snapshot.lipSyncWeight, 0.75);

      // A new monotonic seq for the same actor is accepted.
      await runtime.lipSync(
        const LipSyncRmsData(
          actorId: 'pet-1',
          level: 0.25,
          seq: 7,
          tsMs: 1003,
        ),
      );
      expect(backend.lipSyncWeights, hasLength(2));
    },
  );

  test(
    'emotion cues are routed once and replayed seq values are ignored',
    () async {
      await runtime.load(_vrm(asset.path));
      final cue = _cue(tag: 'happy', seq: 42, tsMs: 1700000000200);

      await runtime.emotion(cue);
      await runtime.emotion(cue);

      expect(backend.emotions, hasLength(1));
      expect(backend.emotions.single, cue);
      expect(runtime.snapshot.emotion, cue);
    },
  );

  test(
    'ambient phases throttle and reset on clear',
    () async {
      await runtime.load(_vrm(asset.path));

      await runtime.ambient(0.25, elapsed: const Duration(milliseconds: 16));
      await runtime.ambient(0.25, elapsed: const Duration(milliseconds: 16));
      await runtime.ambient(0.5, elapsed: const Duration(milliseconds: 33));
      await runtime.ambient(0.75, elapsed: const Duration(milliseconds: 16));

      expect(backend.ambientPhases, <double>[0.25, 0.5]);
      expect(runtime.snapshot.ambientElapsed, const Duration(milliseconds: 33));

      await runtime.clear();
      await runtime.load(_vrm(asset.path));
      await runtime.ambient(0.25, elapsed: const Duration(milliseconds: 16));

      expect(backend.ambientPhases, <double>[0.25, 0.5, 0.25]);
    },
  );

  // ---------------- StageCapabilitiesRuntime ----------------

  test(
    'expression label resolves to rawKey; usable:false is blocked',
    () {
      final runtime = StageCapabilitiesRuntime(
        model: modelWith(
          expressionCapabilities: <Map<String, dynamic>>[
            <String, dynamic>{
              'rawKey': 'smile',
              'label': 'Smile',
              'usable': true,
            },
            <String, dynamic>{
              'rawKey': 'angry_face',
              'label': 'Angry',
              'usable': false,
            },
          ],
        ),
      );

      expect(runtime.resolveExpression('Smile')?.rawKey, 'smile');
      expect(runtime.resolveExpression('smile')?.rawKey, 'smile');
      expect(runtime.resolvePlayableExpression('smile'), 'smile');

      final angry = runtime.resolveExpression('Angry');
      expect(angry?.rawKey, 'angry_face');
      expect(angry?.usable, isFalse);
      expect(runtime.resolvePlayableExpression('Angry'), isNull);
      expect(runtime.resolvePlayableExpression('angry_face'), isNull);

      expect(runtime.resolvePlayableExpression('nope'), isNull);
    },
  );

  test(
    'saved vfxMappings take precedence over defaultVfxMappings',
    () {
      // 'anger' defaults to archetype 'fire'; a saved binding remaps it.
      final runtime = StageCapabilitiesRuntime(
        model: modelWith(
          vfxMappings: <String, List<String>>{
            'joy': <String>['anger'],
          },
        ),
      );

      expect(runtime.resolveVfx('anger')?.archetype, 'joy');
      expect(runtime.resolveVfx('anger')?.duration, kDefaultVfxAuraDuration);

      // Direct archetype names resolve immediately.
      expect(runtime.resolveVfx('magic')?.archetype, 'magic');
      // Keywords fall back to defaults when no saved binding exists.
      expect(runtime.resolveVfx('spark')?.archetype, 'electric');
      // Unknown keywords resolve to nothing.
      expect(runtime.resolveVfx('nope'), isNull);
    },
  );

  test(
    'defaultEnabled outfits activate on initialization',
    () {
      final runtime = StageCapabilitiesRuntime(
        model: modelWith(
          outfits: <Map<String, dynamic>>[
            outfitRow(id: 'base_a', type: StageOutfitType.base,
                defaultEnabled: true),
            outfitRow(id: 'base_b', type: StageOutfitType.base),
            outfitRow(id: 'ov1', type: StageOutfitType.overlay),
          ],
        ),
      );

      final active = runtime.initialActiveOutfits();
      expect(active.contains('base_a'), isTrue);
      expect(active.contains('base_b'), isFalse);
      expect(active.contains('ov1'), isFalse);

      expect(runtime.isOutfitActive('base_a'), isTrue);
      expect(runtime.isOutfitActive('base_b'), isFalse);
    },
  );

  test(
    'selecting a base deactivates sibling bases; re-selecting is a no-op',
    () {
      final runtime = StageCapabilitiesRuntime(
        model: modelWith(
          outfits: <Map<String, dynamic>>[
            outfitRow(id: 'base_a', type: StageOutfitType.base,
                defaultEnabled: true),
            outfitRow(id: 'base_b', type: StageOutfitType.base),
            outfitRow(id: 'ov1', type: StageOutfitType.overlay),
          ],
        ),
      );

      runtime.initialActiveOutfits();
      runtime.toggleOutfit('ov1');
      expect(runtime.isOutfitActive('ov1'), isTrue);

      expect(runtime.toggleOutfit('base_b'), isTrue);
      expect(runtime.isOutfitActive('base_b'), isTrue);
      expect(runtime.isOutfitActive('base_a'), isFalse);
      expect(runtime.isOutfitActive('ov1'), isTrue);

      expect(runtime.toggleOutfit('base_b'), isFalse);
      expect(runtime.toggleOutfit('unknown'), isFalse);
    },
  );

  test(
    'card outfits merge over and replace model outfits by id',
    () {
      final card = <String, dynamic>{
        'extensions': <String, dynamic>{
          'airi': <String, dynamic>{
            'outfits': <Map<String, dynamic>>[
              <String, dynamic>{
                'id': 'card_overlay',
                'name': 'Card Overlay',
                'type': 'overlay',
                'defaultEnabled': true,
                'expressions': <String, dynamic>{'wink': 1.0},
                'meshes': <String>['eye_wink'],
              },
            ],
          },
        },
      };
      final runtime = StageCapabilitiesRuntime.fromSettings(
        card: card,
        stageModel: <String, dynamic>{
          'modelId': 'm1',
          'catalog': <Map<String, dynamic>>[
            <String, dynamic>{
              'id': 'm1',
              'expressionCapabilities': <Map<String, dynamic>>[],
              'motionCapabilities': <Map<String, dynamic>>[],
              'vfxMappings': <String, dynamic>{},
              'outfits': <Map<String, dynamic>>[
                <String, dynamic>{
                  'id': 'card_overlay',
                  'name': 'Stale Model Overlay',
                  'type': 'overlay',
                  'defaultEnabled': false,
                },
              ],
            },
          ],
        },
      );

      expect(runtime.outfits, hasLength(1));
      expect(runtime.outfits.single.name, 'Card Overlay');
      final active = runtime.initialActiveOutfits();
      expect(active.contains('card_overlay'), isTrue);
    },
  );
}