// SPDX-License-Identifier: MIT

// Deterministic unit tests for the exact public API of
// apps/flutter/lib/features/stage/model_stage_state.dart: the lifecycle enum,
// the immutable snapshot, and the typed runtime exception. No platform
// channels, widget pump, or golden artifacts involved.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/model_failure.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';

void main() {
  group('ModelStageStatus covers every lifecycle variant', () {
    test('all five variants are distinct and ordered as declared', () {
      expect(ModelStageStatus.values, [
        ModelStageStatus.none,
        ModelStageStatus.resolving,
        ModelStageStatus.loading,
        ModelStageStatus.ready,
        ModelStageStatus.failed,
      ]);
      expect(ModelStageStatus.values.length, 5);
    });

    test('none means no card or no model named by the card', () {
      expect(ModelStageStatus.none.index, 0);
      expect(ModelStageStatus.none.toString(), 'ModelStageStatus.none');
    });

    test('resolving means the descriptor is being resolved to a local asset', () {
      expect(ModelStageStatus.resolving.index, 1);
    });

    test('loading means the native backend is loading the asset', () {
      expect(ModelStageStatus.loading.index, 2);
    });

    test('ready means the native handle is live', () {
      expect(ModelStageStatus.ready.index, 3);
    });

    test('failed means a loud typed failure with no model shown', () {
      expect(ModelStageStatus.failed.index, 4);
    });
  });

  group('ModelStageSnapshot fields and defaults', () {
    test('constructor defaults leave optional fields null and scalars at zero', () {
      const snapshot = ModelStageSnapshot(
        status: ModelStageStatus.none,
      );

      expect(snapshot.status, ModelStageStatus.none);
      expect(snapshot.handle, isNull);
      expect(snapshot.asset, isNull);
      expect(snapshot.error, isNull);
      expect(snapshot.emotion, isNull);
      expect(snapshot.lipSyncWeight, 0);
      expect(snapshot.ambientElapsed, Duration.zero);
    });

    test('all fields are assigned exactly as passed', () {
      const handle = NativeModelHandle('handle-1');
      const asset = ResolvedModelAsset(
        path: '/cache/model.vrm',
        source: 'file',
        originalValue: 'model.vrm',
        fingerprint: 'abc123',
        byteLength: 1024,
      );
      const error = ModelStageRuntimeException('load-failed', 'boom');
      const emotion = StageExpressionCue(
        tag: 'joy',
        kind: 'expression',
        intensity: 0.8,
        actorId: 'actor-1',
        seq: 7,
        tsMs: 1_000,
      );
      const snapshot = ModelStageSnapshot(
        status: ModelStageStatus.ready,
        handle: handle,
        asset: asset,
        error: error,
        lipSyncWeight: 0.42,
        emotion: emotion,
        ambientElapsed: Duration(seconds: 5),
      );

      expect(snapshot.status, ModelStageStatus.ready);
      expect(snapshot.handle, const TypeMatcher<NativeModelHandle>());
      expect(snapshot.handle!.id, 'handle-1');
      expect(snapshot.asset?.path, '/cache/model.vrm');
      expect(snapshot.asset?.source, 'file');
      expect(snapshot.asset?.originalValue, 'model.vrm');
      expect(snapshot.asset?.fingerprint, 'abc123');
      expect(snapshot.asset?.byteLength, 1024);
      expect(snapshot.error, isA<ModelStageRuntimeException>());
      expect((snapshot.error as ModelStageRuntimeException).code, 'load-failed');
      expect(snapshot.lipSyncWeight, 0.42);
      expect(snapshot.emotion?.tag, 'joy');
      expect(snapshot.emotion?.intensity, 0.8);
      expect(snapshot.emotion?.actorId, 'actor-1');
      expect(snapshot.emotion?.seq, 7);
      expect(snapshot.emotion?.tsMs, 1_000);
      expect(snapshot.ambientElapsed, const Duration(seconds: 5));
    });

    test('lipSyncWeight accepts boundary and extreme values', () {
      const zero = ModelStageSnapshot(
        status: ModelStageStatus.ready,
        lipSyncWeight: 0.0,
      );
      const one = ModelStageSnapshot(
        status: ModelStageStatus.ready,
        lipSyncWeight: 1.0,
      );
      const over = ModelStageSnapshot(
        status: ModelStageStatus.ready,
        lipSyncWeight: 2.5,
      );
      const negative = ModelStageSnapshot(
        status: ModelStageStatus.ready,
        lipSyncWeight: -1.0,
      );

      expect(zero.lipSyncWeight, 0.0);
      expect(one.lipSyncWeight, 1.0);
      expect(over.lipSyncWeight, 2.5);
      expect(negative.lipSyncWeight, -1.0);
    });

    test('ambientElapsed accepts zero and non-zero durations', () {
      const zero = ModelStageSnapshot(
        status: ModelStageStatus.none,
        ambientElapsed: Duration.zero,
      );
      const elapsed = ModelStageSnapshot(
        status: ModelStageStatus.ready,
        ambientElapsed: Duration(minutes: 3, seconds: 7),
      );

      expect(zero.ambientElapsed, Duration.zero);
      expect(elapsed.ambientElapsed.inSeconds, 187);
    });
  });

  group('ModelStageSnapshot.isReady transition semantics', () {
    test('isReady is true only for the ready variant', () {
      expect(const ModelStageSnapshot(status: ModelStageStatus.ready).isReady, isTrue);
    });

    test('isReady is false for every non-ready variant', () {
      for (final status in ModelStageStatus.values) {
        if (status == ModelStageStatus.ready) continue;
        expect(
          ModelStageSnapshot(status: status).isReady,
          isFalse,
          reason: '$status must not be ready',
        );
      }
    });
  });

  group('ModelStageSnapshot equality semantics', () {
    test('two const snapshots with identical fields are identical instances', () {
      const a = ModelStageSnapshot(status: ModelStageStatus.none);
      const b = ModelStageSnapshot(status: ModelStageStatus.none);

      expect(identical(a, b), isTrue);
    });

    test('snapshots differing only in status are not equal', () {
      const a = ModelStageSnapshot(status: ModelStageStatus.loading);
      const b = ModelStageSnapshot(status: ModelStageStatus.ready);

      expect(a == b, isFalse);
    });

    test('snapshots differing only in lipSyncWeight are not equal', () {
      const a = ModelStageSnapshot(status: ModelStageStatus.ready, lipSyncWeight: 0.0);
      const b = ModelStageSnapshot(status: ModelStageStatus.ready, lipSyncWeight: 1.0);

      expect(a == b, isFalse);
    });
  });

  group('ModelStageRuntimeException is a loud typed failure', () {
    test('code and message are assigned exactly as passed', () {
      const exception = ModelStageRuntimeException(
        'cache-directory',
        'cache lookup failed',
      );

      expect(exception.code, 'cache-directory');
      expect(exception.message, 'cache lookup failed');
    });

    test('implements ModelFailure and is identifiable by code', () {
      const exception = ModelStageRuntimeException('load-failed', 'asset missing');

      expect(exception, isA<ModelFailure>());
    });

    test('toString renders code and message in a stable format', () {
      const exception = ModelStageRuntimeException('load-failed', 'asset missing');

      expect(exception.toString(), 'ModelStageRuntimeException(load-failed): asset missing');
    });

    test('empty code and message are accepted without fabrication', () {
      const exception = ModelStageRuntimeException('', '');

      expect(exception.code, '');
      expect(exception.message, '');
      expect(exception.toString(), 'ModelStageRuntimeException(): ');
    });
  });
}
