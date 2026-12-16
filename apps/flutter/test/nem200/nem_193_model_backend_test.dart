// SPDX-License-Identifier: MIT

// Deterministic unit tests covering the exact public API of
// apps/flutter/lib/features/stage/model_backend.dart: handle/progress value
// objects, backend default implementations, the unavailable backend, the
// registry, and the recording backend. Pure function tests only: no plugin,
// no GPU, no daemon, and no asset on disk.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/model_runtime.dart';
import 'package:anima_control/speech/viseme_analyzer.dart';
import 'package:anima_control/ui/model_stage.dart';

ResolvedModelAsset _asset(String path, {String source = 'file'}) =>
    ResolvedModelAsset(
      path: path,
      source: source,
      originalValue: path,
      fingerprint: 'fp-$path',
      byteLength: 123,
    );

StageExpressionCue _cue({
  String tag = 'happy',
  String kind = 'emotion',
  double intensity = 0.7,
  String actorId = 'actor-1',
  int seq = 3,
  int tsMs = 1000,
}) =>
    StageExpressionCue(
      tag: tag,
      kind: kind,
      intensity: intensity,
      actorId: actorId,
      seq: seq,
      tsMs: tsMs,
    );

void main() {
  group('NativeModelHandle', () {
    test('stores id and optional textureId', () {
      const handle = NativeModelHandle('recording-vrm-0', textureId: 7);
      expect(handle.id, 'recording-vrm-0');
      expect(handle.textureId, 7);
    });

    test('textureId defaults to null', () {
      const handle = NativeModelHandle('recording-mmD-1');
      expect(handle.id, 'recording-mmD-1');
      expect(handle.textureId, isNull);
    });
  });

  group('ModelLoadProgress', () {
    test('stores path, stage, detail and renders label', () {
      const event = ModelLoadProgress(
        path: '/assets/character.vrm',
        stage: 'texture',
        detail: '512x1024',
      );
      expect(event.path, '/assets/character.vrm');
      expect(event.stage, 'texture');
      expect(event.detail, '512x1024');
      expect(event.label, 'character.vrm · texture 512x1024');
    });

    test('detail defaults to empty string and label omits it', () {
      const event = ModelLoadProgress(path: 'model.vrm', stage: 'loaded');
      expect(event.detail, '');
      expect(event.label, 'model.vrm · loaded');
    });

    test('label uses the last path segment across separators', () {
      const event = ModelLoadProgress(
        path: r'C:\Users\me\model.vrm',
        stage: 'begin',
      );
      expect(event.label, 'model.vrm · begin');
    });
  });

  group('ModelBackend default implementations', () {
    test('setOptions defaults to a no-op', () async {
      final backend = _StubBackend();
      await backend.setOptions(const NativeModelHandle('h'), {'x': 1});
    });

    test('setAmbientPhase defaults to a no-op', () async {
      final backend = _StubBackend();
      await backend.setAmbientPhase(const NativeModelHandle('h'), 0.5);
    });

    test('loadMotion throws motion-unsupported', () async {
      final backend = _StubBackend();
      await expectLater(
        backend.loadMotion(const NativeModelHandle('h'), 'wave', 'wave.asset'),
        throwsA(isA<ModelBackendException>().having(
          (e) => e.code,
          'code',
          'motion-unsupported',
        )),
      );
    });

    test('playMotion throws motion-unsupported', () async {
      final backend = _StubBackend();
      await expectLater(
        backend.playMotion(const NativeModelHandle('h'), 'wave'),
        throwsA(isA<ModelBackendException>().having(
          (e) => e.code,
          'code',
          'motion-unsupported',
        )),
      );
    });

    test('stopMotion throws motion-unsupported', () async {
      final backend = _StubBackend();
      await expectLater(
        backend.stopMotion(const NativeModelHandle('h')),
        throwsA(isA<ModelBackendException>().having(
          (e) => e.code,
          'code',
          'motion-unsupported',
        )),
      );
    });

    test('setVisemes delegates to setLipSync via maxWeight', () async {
      final weights = <double>[];
      final backend = _StubBackend()..lipSync = (_, w) async {
        weights.add(w);
      };
      await backend.setVisemes(
        const NativeModelHandle('h'),
        VisemeWeights(aa: 0.2, ou: 0.8),
      );
      expect(weights, [0.8]);
    });

    test('setVisemes with all-zero weights delegates maxWeight 0', () async {
      final weights = <double>[];
      final backend = _StubBackend()..lipSync = (_, w) async {
        weights.add(w);
      };
      await backend.setVisemes(
        const NativeModelHandle('h'),
        VisemeWeights.zero,
      );
      expect(weights, [0.0]);
    });

    test('dispose is idempotent on a stub backend', () async {
      final backend = _StubBackend();
      const handle = NativeModelHandle('h');
      await backend.dispose(handle);
      await backend.dispose(handle);
    });
  });

  group('UnavailableModelBackend', () {
    test('load throws runtime-unavailable with cubism license message', () async {
      const backend = UnavailableModelBackend(
        ModelKind.live2d,
        ModelRuntimeBlocker.cubismLicense,
      );
      await expectLater(
        backend.load(_asset('model.moc3')),
        throwsA(
          isA<ModelBackendException>().having(
            (e) => e.message,
            'message',
            startsWith('Live2D needs a user-fetched Cubism Core'),
          ),
        ),
      );
    });

    test('load throws runtime-unavailable with missing runtime message', () async {
      const backend = UnavailableModelBackend(
        ModelKind.vrm,
        ModelRuntimeBlocker.missingRuntime,
      );
      await expectLater(
        backend.load(_asset('character.vrm')),
        throwsA(
          isA<ModelBackendException>().having(
            (e) => e.code,
            'code',
            'runtime-unavailable',
          ).having(
            (e) => e.message,
            'message',
            'The native renderer for vrm is not available in this build.',
          ),
        ),
      );
    });

    test('kind and blocker are stored exactly', () {
      const backend = UnavailableModelBackend(
        ModelKind.mmd,
        ModelRuntimeBlocker.missingRuntime,
      );
      expect(backend.kind, ModelKind.mmd);
      expect(backend.blocker, ModelRuntimeBlocker.missingRuntime);
    });

    test('setOptions, setLipSync, setVisemes, setEmotion, setAmbientPhase, '
        'dispose are no-ops', () async {
      const backend = UnavailableModelBackend(
        ModelKind.spine,
        ModelRuntimeBlocker.cubismLicense,
      );
      const handle = NativeModelHandle('h');
      await backend.setOptions(handle, {'a': 1});
      await backend.setLipSync(handle, 0.5);
      await backend.setVisemes(handle, VisemeWeights(aa: 1.0));
      await backend.setEmotion(handle, _cue());
      await backend.setAmbientPhase(handle, 0.3);
      await backend.dispose(handle);
    });

    test('loadProgress is the empty stream', () async {
      const backend = UnavailableModelBackend(
        ModelKind.live2d,
        ModelRuntimeBlocker.cubismLicense,
      );
      await expectLater(backend.loadProgress, emitsDone);
    });
  });

  group('ModelBackendException', () {
    test('stores code and message and renders toString', () {
      const error = ModelBackendException('runtime-unavailable', 'boom');
      expect(error.code, 'runtime-unavailable');
      expect(error.message, 'boom');
      expect(error.toString(), 'ModelBackendException(runtime-unavailable): boom');
    });

    test('is a ModelBackendException with exact code/message', () {
      const error = ModelBackendException('unknown-kind', 'No native renderer.');
      expect(error.runtimeType, ModelBackendException);
      expect(error.code, 'unknown-kind');
      expect(error.message, 'No native renderer.');
    });
  });

  group('ModelBackendRegistry', () {
    final defaultRegistry = ModelBackendRegistry.fromRuntimes();

    test('fromRuntimes registers every kind from kModelRuntimes', () {
      expect(defaultRegistry.backendFor(ModelKind.vrm), isA<ModelBackend>());
      expect(defaultRegistry.backendFor(ModelKind.spine), isA<ModelBackend>());
      expect(defaultRegistry.backendFor(ModelKind.mmd), isA<ModelBackend>());
      expect(defaultRegistry.backendFor(ModelKind.live2d), isA<ModelBackend>());
    });

    test('backendFor throws unknown-kind for an unregistered kind', () {
      expect(
        () => defaultRegistry.backendFor(ModelKind.none),
        throwsA(
          isA<ModelBackendException>().having(
            (e) => e.code,
            'code',
            'unknown-kind',
          ),
        ),
      );
      expect(
        () => defaultRegistry.backendFor(ModelKind.tachie),
        throwsA(isA<ModelBackendException>().having(
          (e) => e.code,
          'code',
          'unknown-kind',
        )),
      );
    });

    test('fromRuntimes with create builds live backends for unblocked kinds', () {
      final registry = ModelBackendRegistry.fromRuntimes(
        create: (info) => _LiveStub(info.kind),
      );
      expect(registry.backendFor(ModelKind.vrm), isA<_LiveStub>());
      expect(registry.backendFor(ModelKind.live2d), isA<_LiveStub>());
    });

    test('fromRuntimes with supportedKinds blocks unsupported kinds', () {
      final registry = ModelBackendRegistry.fromRuntimes(
        supportedKinds: <ModelKind>{ModelKind.vrm},
      );
      expect(registry.backendFor(ModelKind.vrm), isA<UnavailableModelBackend>());
      expect(
        registry.backendFor(ModelKind.spine),
        isA<UnavailableModelBackend>(),
      );
    });

    test('loadProgress merges events from every registered backend', () async {
      const probe = ModelLoadProgress(path: 'p', stage: 'begin');
      final recording = RecordingModelBackend(ModelKind.vrm);
      final registry = ModelBackendRegistry(<ModelKind, ModelBackend>{
        ModelKind.vrm: recording,
      });
      final merged = registry.loadProgress.first;
      recording.emitProgress(probe);
      expect(await merged, probe);
    });
  });

  group('RecordingModelBackend', () {
    test('load records the asset and options and returns an incrementing handle',
        () async {
      final backend = RecordingModelBackend(ModelKind.vrm);
      final asset = _asset('character.vrm');
      final handle = await backend.load(asset, options: {'quality': 'high'});
      expect(backend.loaded, [asset]);
      expect(backend.lastLoadOptions, {'quality': 'high'});
      expect(handle.id, 'recording-vrm-0');
      expect(handle.textureId, 1);

      final handle2 = await backend.load(asset);
      expect(handle2.id, 'recording-vrm-1');
      expect(handle2.textureId, 2);
      expect(backend.lastLoadOptions, isNull);
    });

    test('load invokes the onLoad hook with the asset', () async {
      final backend = RecordingModelBackend(ModelKind.spine);
      final received = <ResolvedModelAsset>[];
      backend.onLoad = (asset) async {
        received.add(asset);
      };
      await backend.load(_asset('skeleton.skel'));
      expect(received.length, 1);
      expect(received.first.path, 'skeleton.skel');
    });

    test('setOptions records options maps in call order', () async {
      final backend = RecordingModelBackend(ModelKind.mmd);
      const handle = NativeModelHandle('h');
      await backend.setOptions(handle, {'a': 1});
      await backend.setOptions(handle, {'b': 2});
      expect(backend.optionsUpdates, [{'a': 1}, {'b': 2}]);
    });

    test('setLipSync records weights', () async {
      final backend = RecordingModelBackend(ModelKind.vrm);
      const handle = NativeModelHandle('h');
      await backend.setLipSync(handle, 0.25);
      await backend.setLipSync(handle, 0.75);
      expect(backend.lipSyncWeights, [0.25, 0.75]);
    });

    test('setVisemes records the full viseme weights', () async {
      final backend = RecordingModelBackend(ModelKind.vrm);
      const handle = NativeModelHandle('h');
      await backend.setVisemes(
        handle,
        VisemeWeights(aa: 0.1, ih: 0.2, ou: 0.3, ee: 0.4, oh: 0.5),
      );
      expect(backend.visemeWeights.length, 1);
      expect(backend.visemeWeights.first.aa, 0.1);
      expect(backend.visemeWeights.first.maxWeight, 0.5);
    });

    test('loadMotion records name and assetPath', () async {
      final backend = RecordingModelBackend(ModelKind.vrm);
      const handle = NativeModelHandle('h');
      await backend.loadMotion(handle, 'wave', 'wave.asset');
      expect(backend.loadedMotions, [('wave', 'wave.asset')]);
    });

    test('playMotion records name, loop, crossfadeSeconds, timeScale', () async {
      final backend = RecordingModelBackend(ModelKind.vrm);
      const handle = NativeModelHandle('h');
      await backend.playMotion(
        handle,
        'idle',
        loop: true,
        crossfadeSeconds: 0.5,
        timeScale: 1.2,
      );
      expect(backend.motions, [
        ('idle', true, 0.5, 1.2),
      ]);
    });

    test('playMotion defaults loop/crossfadeSeconds to null and timeScale to 1.0',
        () async {
      final backend = RecordingModelBackend(ModelKind.vrm);
      const handle = NativeModelHandle('h');
      await backend.playMotion(handle, 'idle');
      expect(backend.motions, [('idle', null, null, 1.0)]);
    });

    test('stopMotion records fadeSeconds with the default', () async {
      final backend = RecordingModelBackend(ModelKind.vrm);
      const handle = NativeModelHandle('h');
      await backend.stopMotion(handle);
      expect(backend.motionStops, [0.3]);

      await backend.stopMotion(handle, fadeSeconds: 0.7);
      expect(backend.motionStops, [0.3, 0.7]);
    });

    test('setEmotion records the cue', () async {
      final backend = RecordingModelBackend(ModelKind.vrm);
      const handle = NativeModelHandle('h');
      final cue = _cue(tag: 'angry', intensity: 0.9);
      await backend.setEmotion(handle, cue);
      expect(backend.emotions, [cue]);
    });

    test('setAmbientPhase records phases', () async {
      final backend = RecordingModelBackend(ModelKind.vrm);
      const handle = NativeModelHandle('h');
      await backend.setAmbientPhase(handle, 0.1);
      await backend.setAmbientPhase(handle, 0.9);
      expect(backend.ambientPhases, [0.1, 0.9]);
    });

    test('dispose records the handle and is idempotent', () async {
      final backend = RecordingModelBackend(ModelKind.vrm);
      const handle = NativeModelHandle('h');
      await backend.dispose(handle);
      await backend.dispose(handle);
      expect(backend.disposed, [handle, handle]);
    });

    test('loadProgress emits events pushed via emitProgress', () async {
      final backend = RecordingModelBackend(ModelKind.live2d);
      const event = ModelLoadProgress(path: 'm.moc3', stage: 'loaded');
      final received = backend.loadProgress.first;
      backend.emitProgress(event);
      expect(await received, event);
    });
  });
}

class _StubBackend extends ModelBackend {
  @override
  final ModelKind kind = ModelKind.vrm;

  Future<void> Function(NativeModelHandle, double)? lipSync;

  @override
  Future<NativeModelHandle> load(ResolvedModelAsset asset,
      {Map<String, dynamic>? options}) async {
    return const NativeModelHandle('stub-0');
  }

  @override
  Future<void> setLipSync(
    NativeModelHandle handle,
    double weight,
  ) async {
    await lipSync?.call(handle, weight);
  }

  @override
  Stream<ModelLoadProgress> get loadProgress =>
      const Stream<ModelLoadProgress>.empty();

  @override
  Future<void> setEmotion(
    NativeModelHandle handle,
    StageExpressionCue cue,
  ) async {}

  @override
  Future<void> setAmbientPhase(
    NativeModelHandle handle,
    double phase,
  ) async {}

  @override
  Future<void> dispose(NativeModelHandle handle) async {}
}

class _LiveStub extends ModelBackend {
  _LiveStub(this.kind);

  @override
  final ModelKind kind;

  @override
  Future<NativeModelHandle> load(ResolvedModelAsset asset,
      {Map<String, dynamic>? options}) async {
    return NativeModelHandle('stub-${kind.name}');
  }

  @override
  Stream<ModelLoadProgress> get loadProgress =>
      const Stream<ModelLoadProgress>.empty();

  @override
  Future<void> setLipSync(NativeModelHandle handle, double weight) async {}

  @override
  Future<void> setEmotion(
    NativeModelHandle handle,
    StageExpressionCue cue,
  ) async {}

  @override
  Future<void> setAmbientPhase(
    NativeModelHandle handle,
    double phase,
  ) async {}

  @override
  Future<void> dispose(NativeModelHandle handle) async {}
}
