// SPDX-License-Identifier: MIT

import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('isReady is true only for ready and false for every other status', () {
    const expected = <ModelStageStatus, bool>{
      ModelStageStatus.none: false,
      ModelStageStatus.resolving: false,
      ModelStageStatus.loading: false,
      ModelStageStatus.ready: true,
      ModelStageStatus.failed: false,
    };
    expect(ModelStageStatus.values.length, 5);
    for (final status in ModelStageStatus.values) {
      expect(
        ModelStageSnapshot(status: status).isReady,
        expected[status],
        reason: 'isReady for $status',
      );
    }
  });

  test('snapshot defaults are exact for non-required fields', () {
    const snapshot = ModelStageSnapshot(status: ModelStageStatus.none);
    expect(snapshot.status, ModelStageStatus.none);
    expect(snapshot.handle, isNull);
    expect(snapshot.asset, isNull);
    expect(snapshot.error, isNull);
    expect(snapshot.lipSyncWeight, 0.0);
    expect(snapshot.emotion, isNull);
    expect(snapshot.ambientElapsed, Duration.zero);
    expect(snapshot.isReady, isFalse);
  });

  test('snapshot stores explicitly provided fields verbatim', () {
    final error = StateError('backend exploded');
    final snapshot = ModelStageSnapshot(
      status: ModelStageStatus.failed,
      error: error,
      lipSyncWeight: 0.75,
      ambientElapsed: const Duration(seconds: 42),
    );
    expect(snapshot.status, ModelStageStatus.failed);
    expect(snapshot.handle, isNull);
    expect(snapshot.asset, isNull);
    expect(identical(snapshot.error, error), isTrue);
    expect(snapshot.lipSyncWeight, 0.75);
    expect(snapshot.emotion, isNull);
    expect(snapshot.ambientElapsed, const Duration(seconds: 42));
    expect(snapshot.isReady, isFalse);
  });

  test('ready snapshot with non-default lipSyncWeight still reports ready', () {
    const snapshot = ModelStageSnapshot(
      status: ModelStageStatus.ready,
      lipSyncWeight: 1.0,
      ambientElapsed: Duration(minutes: 3),
    );
    expect(snapshot.isReady, isTrue);
    expect(snapshot.lipSyncWeight, 1.0);
    expect(snapshot.ambientElapsed, const Duration(minutes: 3));
  });

  test('exception stores code and message and formats toString exactly', () {
    const e = ModelStageRuntimeException('model_load_failed', 'asset missing');
    expect(e.code, 'model_load_failed');
    expect(e.message, 'asset missing');
    expect(e.toString(), 'ModelStageRuntimeException(model_load_failed): asset missing');
  });

  test('exception with empty message keeps exact trailing colon-space', () {
    const e = ModelStageRuntimeException('disposed', '');
    expect(e.code, 'disposed');
    expect(e.message, '');
    expect(e.toString(), 'ModelStageRuntimeException(disposed): ');
  });
}
