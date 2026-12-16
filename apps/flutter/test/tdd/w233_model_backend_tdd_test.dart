// SPDX-License-Identifier: MIT
// L24 W233: uncovered lines in model_backend.dart — default ModelBackend
// setOptions (70), UnavailableModelBackend no-op sinks (118-137),
// ModelBackendException.toString (153-154), RecordingModelBackend
// emitProgress (245), plus adjacent load-error / registry branches.

import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/model_failure.dart';
import 'package:anima_control/features/stage/model_runtime.dart';
import 'package:anima_control/ui/model_stage.dart';
import 'package:flutter_test/flutter_test.dart';

const _asset = ResolvedModelAsset(
  path: '/models/aoi.vrm',
  source: 'file',
  originalValue: '/models/aoi.vrm',
  fingerprint: 'fp-1',
  byteLength: 42,
);

const _handle = NativeModelHandle('h-1', textureId: 9);

const _cue = StageExpressionCue(
  tag: 'happy',
  kind: 'emotion',
  intensity: 0.7,
  actorId: 'aoi',
  seq: 3,
  tsMs: 100,
);

/// Extends (not implements) ModelBackend so the default no-op
/// setOptions body is the one exercised (`setAmbientPhase` is abstract).
class _MinimalBackend extends ModelBackend {
  _MinimalBackend(this._kind);

  final ModelKind _kind;
  final List<NativeModelHandle> disposedHandles = <NativeModelHandle>[];

  @override
  ModelKind get kind => _kind;

  @override
  Stream<ModelLoadProgress> get loadProgress =>
      const Stream<ModelLoadProgress>.empty();

  @override
  Future<NativeModelHandle> load(
    ResolvedModelAsset asset, {
    Map<String, dynamic>? options,
  }) async =>
      NativeModelHandle('minimal-${asset.path}');

  @override
  Future<void> setLipSync(NativeModelHandle handle, double weight) async {}

  @override
  Future<void> setEmotion(NativeModelHandle handle, StageExpressionCue cue) async {}

  @override
  Future<void> setAmbientPhase(NativeModelHandle handle, double phase) async {}

  @override
  Future<void> dispose(NativeModelHandle handle) async {
    disposedHandles.add(handle);
  }
}

void main() {
  group('default ModelBackend.setOptions (line 70)', () {
    test('extending backend inherits no-op setOptions', () async {
      final backend = _MinimalBackend(ModelKind.vrm);
      final handle = await backend.load(_asset, options: const {'a': 1});

      // Must complete without throwing and without needing an override.
      await backend.setOptions(handle, const {'scale': 2.0});
      await backend.dispose(handle);

      expect(handle.id, 'minimal-/models/aoi.vrm');
      expect(backend.disposedHandles, [handle]);
    });
  });

  group('UnavailableModelBackend no-op sinks (118, 124, 127, 133, 136)', () {
    test('every sink completes silently for missingRuntime blocker', () async {
      const backend = UnavailableModelBackend(
        ModelKind.mmd,
        ModelRuntimeBlocker.missingRuntime,
      );

      await backend.setOptions(_handle, const {'x': 1});
      await backend.setLipSync(_handle, 0.9);
      await backend.setEmotion(_handle, _cue);
      await backend.setAmbientPhase(_handle, 1.0);
      await backend.dispose(_handle);
      // Idempotent: a second dispose is also a no-op.
      await backend.dispose(_handle);

      expect(backend.kind, ModelKind.mmd);
      expect(backend.blocker, ModelRuntimeBlocker.missingRuntime);
    });

    test('loadProgress is an immediately-empty stream', () async {
      const backend = UnavailableModelBackend(
        ModelKind.vrm,
        ModelRuntimeBlocker.missingRuntime,
      );
      expect(await backend.loadProgress.toList(), isEmpty);
    });

    test('cubismLicense load throws Cubism-specific runtime-unavailable', () async {
      const backend = UnavailableModelBackend(
        ModelKind.live2d,
        ModelRuntimeBlocker.cubismLicense,
      );

      Object? caught;
      try {
        await backend.load(_asset);
      } catch (e) {
        caught = e;
      }
      expect(caught, isA<ModelBackendException>());
      expect(caught, isA<ModelFailure>());
      final failure = caught! as ModelBackendException;
      expect(failure.code, 'runtime-unavailable');
      expect(failure.message, contains('Cubism Core'));
      expect(failure.message, contains('user-fetched'));
      expect(failure.toString(), contains('runtime-unavailable'));
    });

    test('missingRuntime load throws generic message naming the kind', () async {
      const backend = UnavailableModelBackend(
        ModelKind.spine,
        ModelRuntimeBlocker.missingRuntime,
      );

      await expectLater(
        backend.load(_asset, options: const {'k': true}),
        throwsA(
          isA<ModelBackendException>()
              .having((e) => e.code, 'code', 'runtime-unavailable')
              .having((e) => e.message, 'message',
                  contains('spine')),
        ),
      );
    });
  });

  group('ModelBackendException.toString (153-154)', () {
    test('formats as ModelBackendException(code): message', () {
      const e = ModelBackendException('unknown-kind', 'Nope for none.');
      expect(e.toString(), 'ModelBackendException(unknown-kind): Nope for none.');
      expect(e.code, 'unknown-kind');
      expect(e.message, 'Nope for none.');
      expect(e, isA<ModelFailure>());
    });

    test('empty code/message still format literally', () {
      const e = ModelBackendException('', '');
      expect(e.toString(), 'ModelBackendException(): ');
    });
  });

  group('RecordingModelBackend.emitProgress (245) and load recording', () {
    late RecordingModelBackend backend;

    setUp(() => backend = RecordingModelBackend(ModelKind.vrm));
    tearDown(() => backend.progressController.close());

    test('emitProgress delivers to loadProgress listeners in order', () async {
      const first = ModelLoadProgress(path: '/m/aoi.vrm', stage: 'begin');
      const second = ModelLoadProgress(
        path: r'C:\models\aoi.vrm',
        stage: 'texture',
        detail: '512x1024',
      );
      final received = <ModelLoadProgress>[];
      final sub = backend.loadProgress.listen(received.add);
      addTearDown(sub.cancel);

      backend.emitProgress(first);
      backend.emitProgress(second);
      await pumpEventQueue();

      expect(received, [first, second]);
      expect(received.first.label, 'aoi.vrm · begin');
      expect(received.last.label, 'aoi.vrm · texture 512x1024');
    });

    test('sequential loads mint increasing ids/textures and record options', () async {
      final h1 = await backend.load(_asset, options: const {'scale': 1.5});
      expect(h1.id, 'recording-vrm-0');
      expect(h1.textureId, 1);
      expect(backend.lastLoadOptions, const {'scale': 1.5});
      expect(backend.loaded, [_asset]);

      final h2 = await backend.load(_asset);
      expect(h2.id, 'recording-vrm-1');
      expect(h2.textureId, 2);
      expect(backend.lastLoadOptions, isNull);
      expect(backend.loaded, [_asset, _asset]);
    });

    test('onLoad throwing prevents loaded entry but records options first', () async {
      backend.onLoad = (_) async => throw StateError('gpu gone');

      await expectLater(
        backend.load(_asset, options: const {'dry': true}),
        throwsStateError,
      );
      expect(backend.loaded, isEmpty);
      expect(backend.lastLoadOptions, const {'dry': true});
    });

    test('sinks record weights, cues, phases, options, disposals verbatim', () async {
      final handle = await backend.load(_asset);
      await backend.setLipSync(handle, 0.25);
      await backend.setEmotion(handle, _cue);
      await backend.setAmbientPhase(handle, 0.75);
      await backend.setOptions(handle, const {'ambient': 0.3});
      await backend.dispose(handle);

      expect(backend.lipSyncWeights, [0.25]);
      expect(backend.emotions, [_cue]);
      expect(backend.ambientPhases, [0.75]);
      expect(backend.optionsUpdates, [
        const {'ambient': 0.3},
      ]);
      expect(backend.disposed, [handle]);
    });
  });

  group('ModelBackendRegistry branches around uncovered sinks', () {
    test('backendFor unknown kind throws unknown-kind naming it', () {
      final registry = ModelBackendRegistry(const {});
      expect(
        () => registry.backendFor(ModelKind.none),
        throwsA(
          isA<ModelBackendException>()
              .having((e) => e.code, 'code', 'unknown-kind')
              .having((e) => e.message, 'message', contains('none')),
        ),
      );
    });

    test('fromRuntimes without create falls back to Unavailable for all', () async {
      final registry = ModelBackendRegistry.fromRuntimes();
      final backend = registry.backendFor(ModelKind.vrm);
      expect(backend, isA<UnavailableModelBackend>());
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
      // Fallback backends still accept the no-op sinks.
      await backend.setOptions(_handle, const {});
      await backend.dispose(_handle);
    });

    test('fromRuntimes honors supportedKinds and create only for unblocked', () async {
      final createdFor = <ModelKind>[];
      final registry = ModelBackendRegistry.fromRuntimes(
        supportedKinds: const {ModelKind.vrm},
        create: (info) {
          createdFor.add(info.kind);
          return RecordingModelBackend(info.kind);
        },
      );
      addTearDown(() {
        for (final info in kModelRuntimes) {
          final b = registry.backendFor(info.kind);
          if (b is RecordingModelBackend) {
            b.progressController.close();
          }
        }
      });

      expect(createdFor, [ModelKind.vrm]);
      expect(registry.backendFor(ModelKind.vrm), isA<RecordingModelBackend>());
      expect(registry.backendFor(ModelKind.mmd), isA<UnavailableModelBackend>());
      await expectLater(
        registry.backendFor(ModelKind.mmd).load(_asset),
        throwsA(isA<ModelBackendException>()),
      );
    });

    test('merged loadProgress is cached and forwards emitProgress + errors', () async {
      final recording = RecordingModelBackend(ModelKind.spine);
      addTearDown(recording.progressController.close);
      final registry = ModelBackendRegistry({ModelKind.spine: recording});

      expect(identical(registry.loadProgress, registry.loadProgress), isTrue);

      const event = ModelLoadProgress(path: '/x/bg.png', stage: 'loaded');
      final next = registry.loadProgress.first;
      await pumpEventQueue();
      recording.emitProgress(event);
      expect(await next, event);

      final errFuture = registry.loadProgress.first.then<Object?>(
        (_) => null,
        onError: (Object e) => e,
      );
      await pumpEventQueue();
      recording.progressController.addError(StateError('stream broke'));
      expect(await errFuture, isA<StateError>());
    });
  });
}
