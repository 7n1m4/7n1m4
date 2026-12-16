// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/model_expression.dart';

void main() {
  test('emotion cue maps tag/kind/intensity with clamping', () {
    const cue = StageExpressionCue(
      tag: 'happy',
      kind: 'emotion',
      intensity: 0.7,
      actorId: 'actor-1',
      seq: 3,
      tsMs: 1000,
    );

    expect(cue.tag, 'happy');
    expect(cue.kind, 'emotion');
    expect(cue.intensity, 0.7);
    expect(cue.actorId, 'actor-1');
    expect(cue.seq, 3);
    expect(cue.tsMs, 1000);
    expect(cue.isNonFacial, isFalse);
    expect(cue.isMotion, isFalse);
    expect(cue.durationMs, isNull);
    expect(cue.sessionId, isNull);
  });

  test('motion and vfx kinds are non-facial', () {
    const motion = StageExpressionCue(
      tag: 'wave',
      kind: 'motion',
      intensity: 1.0,
      actorId: 'actor-1',
      seq: 1,
      tsMs: 0,
    );
    expect(motion.isNonFacial, isTrue);
    expect(motion.isMotion, isTrue);

    const vfx = StageExpressionCue(
      tag: 'sparkle',
      kind: 'vfx',
      intensity: 0.5,
      actorId: 'actor-1',
      seq: 2,
      tsMs: 0,
    );
    expect(vfx.isNonFacial, isTrue);
    expect(vfx.isMotion, isFalse);
  });

  test('parseExpressionCue clamps intensity to 0..1', () {
    final low = parseExpressionCue({
      'tag': 'sad', 'kind': 'emotion', 'intensity': -0.5, 'actor_id': 'a',
      'seq': 1, 'ts_ms': 0,
    });
    expect(low, isNotNull);
    expect(low!.intensity, 0.0);

    final high = parseExpressionCue({
      'tag': 'sad', 'kind': 'emotion', 'intensity': 1.5, 'actor_id': 'a',
      'seq': 2, 'ts_ms': 0,
    });
    expect(high, isNotNull);
    expect(high!.intensity, 1.0);
  });

  test('parseExpressionCue preserves durationMs and sessionId', () {
    final cue = parseExpressionCue({
      'tag': 'happy',
      'kind': 'emotion',
      'intensity': 0.8,
      'actor_id': 'actor-1',
      'seq': 4,
      'ts_ms': 5000,
      'duration_ms': 2500,
      'session_id': 'sess-42',
    });

    expect(cue, isNotNull);
    expect(cue!.durationMs, 2500);
    expect(cue.sessionId, 'sess-42');
    expect(cue.tag, 'happy');
    expect(cue.kind, 'emotion');
    expect(cue.intensity, 0.8);
    expect(cue.seq, 4);
    expect(cue.tsMs, 5000);
  });

  test('parseExpressionCue rejects unknown kind and malformed frames', () {
    expect(parseExpressionCue({
      'tag': 'happy',
      'kind': 'unknown_kind',
      'intensity': 0.5,
      'actor_id': 'actor-1',
      'seq': 1,
      'ts_ms': 0,
    }), isNull);

    expect(parseExpressionCue({
      'tag': 'happy',
      'kind': 'emotion',
      'intensity': 0.5,
      'actor_id': 'actor-1',
      'seq': 1,
      'ts_ms': 0,
      'duration_ms': -1,
    }), isNull);

    expect(parseExpressionCue({
      'tag': '',
      'kind': 'emotion',
      'intensity': 0.5,
      'actor_id': 'actor-1',
      'seq': 1,
      'ts_ms': 0,
    }), isNull);

    expect(parseExpressionCue({
      'tag': 'happy',
      'kind': 'emotion',
      'intensity': 0.5,
      'actor_id': 'actor-1',
      'seq': 1,
      'ts_ms': 0,
      'session_id': 123,
    }), isNull);

    expect(parseExpressionCue({
      'tag': 'happy',
      'kind': 'emotion',
      'intensity': double.nan,
      'actor_id': 'actor-1',
      'seq': 1,
      'ts_ms': 0,
    }), isNull);
  });

  test('parseExpressionCue filters by actorId and preserves unknown tag names', () {
    final other = parseExpressionCue({
      'tag': 'strange_tag',
      'kind': 'vfx',
      'intensity': 0.3,
      'actor_id': 'actor-2',
      'seq': 7,
      'ts_ms': 9999,
    }, actorId: 'actor-1');
    expect(other, isNull);

    final matched = parseExpressionCue({
      'tag': 'strange_tag',
      'kind': 'vfx',
      'intensity': 0.3,
      'actor_id': 'actor-2',
      'seq': 7,
      'ts_ms': 9999,
    }, actorId: 'actor-2');
    expect(matched, isNotNull);
    expect(matched!.tag, 'strange_tag');
    expect(matched.kind, 'vfx');
    expect(matched.intensity, 0.3);
    expect(matched.sessionId, isNull);
    expect(matched.durationMs, isNull);
  });

  test('equality is identity-based (no field-based == override)', () {
    const a = StageExpressionCue(
      tag: 'happy', kind: 'emotion', intensity: 0.8, actorId: 'a', seq: 1,
      tsMs: 1000, durationMs: 500, sessionId: 's',
    );
    const sameFields = StageExpressionCue(
      tag: 'happy', kind: 'emotion', intensity: 0.8, actorId: 'a', seq: 1,
      tsMs: 1000, durationMs: 500, sessionId: 's',
    );
    const differentSeq = StageExpressionCue(
      tag: 'happy', kind: 'emotion', intensity: 0.8, actorId: 'a', seq: 2,
      tsMs: 1000, durationMs: 500, sessionId: 's',
    );

    // No custom `==` override: equality reduces to object identity. Const
    // instances with identical fields are canonicalized to one instance.
    expect(a == sameFields, isTrue);
    expect(identical(a, sameFields), isTrue);
    expect(a.hashCode == sameFields.hashCode, isTrue);
    expect(a == differentSeq, isFalse);
    expect(identical(a, differentSeq), isFalse);
    expect(a == a, isTrue);
  });
}
