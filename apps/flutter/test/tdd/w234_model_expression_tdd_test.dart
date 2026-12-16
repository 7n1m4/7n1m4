// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_expression.dart';

Map<String, dynamic> payload({
  Object? tag = 'happy',
  Object? kind = 'emotion',
  Object? intensity = 0.8,
  Object? actorId = 'pet-1',
  Object? seq = 7,
  Object? tsMs = 1700000000123,
}) => <String, dynamic>{
  'tag': tag,
  'kind': kind,
  'intensity': intensity,
  'actor_id': actorId,
  'seq': seq,
  'ts_ms': tsMs,
};

void main() {
  group('StageExpressionCue.toString', () {
    test('formats an emotion cue with kind, tag, intensity and seq', () {
      const cue = StageExpressionCue(
        tag: 'joy',
        kind: 'emotion',
        intensity: 0.75,
        actorId: 'pet-1',
        seq: 42,
        tsMs: 1700000000123,
      );
      expect(cue.toString(), 'StageExpressionCue(emotion:joy @ 0.75, seq 42)');
    });

    test('formats motion and vfx cues without actor or timestamp text', () {
      const motion = StageExpressionCue(
        tag: 'wave',
        kind: 'motion',
        intensity: 1.0,
        actorId: 'pet-2',
        seq: 3,
        tsMs: 999,
      );
      const vfx = StageExpressionCue(
        tag: 'sparkle',
        kind: 'vfx',
        intensity: 0.0,
        actorId: '',
        seq: 0,
        tsMs: 0,
      );
      expect(
        motion.toString(),
        'StageExpressionCue(motion:wave @ 1.0, seq 3)',
      );
      expect(vfx.toString(), 'StageExpressionCue(vfx:sparkle @ 0.0, seq 0)');
      expect(
        parseExpressionCue(
          payload(kind: 'vfx', tag: 'glow', intensity: 0.25, seq: 11),
        ).toString(),
        'StageExpressionCue(vfx:glow @ 0.25, seq 11)',
      );
    });

    test('a parsed cue stringifies with the clamped intensity', () {
      final cue = parseExpressionCue(payload(intensity: 1.4, seq: 9));
      expect(cue.toString(), 'StageExpressionCue(emotion:happy @ 1.0, seq 9)');
    });
  });

  group('StageExpressionCue kind predicates', () {
    StageExpressionCue cueFor(String kind) => StageExpressionCue(
      tag: 't',
      kind: kind,
      intensity: 0.5,
      actorId: 'a',
      seq: 1,
      tsMs: 2,
    );

    test('emotion is facial and not motion', () {
      final cue = cueFor('emotion');
      expect(cue.isMotion, isFalse);
      expect(cue.isNonFacial, isFalse);
    });

    test('motion is both motion and non-facial', () {
      final cue = cueFor('motion');
      expect(cue.isMotion, isTrue);
      expect(cue.isNonFacial, isTrue);
    });

    test('vfx is non-facial but not motion', () {
      final cue = cueFor('vfx');
      expect(cue.isMotion, isFalse);
      expect(cue.isNonFacial, isTrue);
    });

    test('any other kind string is facial and not motion when built directly', () {
      for (final kind in ['', 'blob', 'Emotion', 'MOTION']) {
        final cue = cueFor(kind);
        expect(cue.isMotion, isFalse, reason: kind);
        expect(cue.isNonFacial, isFalse, reason: kind);
      }
    });
  });

  group('parseExpressionCue non-finite intensity', () {
    test('NaN intensity is rejected', () {
      expect(parseExpressionCue(payload(intensity: double.nan)), isNull);
    });

    test('positive and negative infinity intensities are rejected', () {
      expect(parseExpressionCue(payload(intensity: double.infinity)), isNull);
      expect(
        parseExpressionCue(payload(intensity: double.negativeInfinity)),
        isNull,
      );
    });

    test('large but finite intensities clamp instead of rejecting', () {
      final high = parseExpressionCue(payload(intensity: 1e308));
      expect(high, isNotNull);
      expect(high!.intensity, 1.0);
      final low = parseExpressionCue(payload(intensity: -1e308));
      expect(low!.intensity, 0.0);
    });
  });

  group('parseExpressionCue tag and kind validation', () {
    test('whitespace-only and non-string tags are rejected', () {
      expect(parseExpressionCue(payload(tag: '   ')), isNull);
      expect(parseExpressionCue(payload(tag: '\t\n')), isNull);
      expect(parseExpressionCue(payload(tag: 42)), isNull);
      expect(parseExpressionCue(payload(tag: null)), isNull);
    });

    test('a tag with surrounding spaces but real content is kept verbatim', () {
      final cue = parseExpressionCue(payload(tag: '  happy  '));
      expect(cue, isNotNull);
      expect(cue!.tag, '  happy  ');
    });

    test('missing fields are rejected', () {
      expect(parseExpressionCue(<String, dynamic>{}), isNull);
      expect(
        parseExpressionCue(payload()..remove('tag')),
        isNull,
      );
      expect(parseExpressionCue(payload()..remove('kind')), isNull);
      expect(parseExpressionCue(payload()..remove('intensity')), isNull);
      expect(parseExpressionCue(payload()..remove('seq')), isNull);
      expect(parseExpressionCue(payload()..remove('ts_ms')), isNull);
    });

    test('kind matching is exact and case-sensitive', () {
      for (final kind in ['Emotion', 'EMOTION', 'Motion', 'VFX', ' emotion']) {
        expect(parseExpressionCue(payload(kind: kind)), isNull, reason: kind);
      }
      expect(parseExpressionCue(payload(kind: 1)), isNull);
      expect(parseExpressionCue(payload(kind: null)), isNull);
    });

    test('each accepted kind parses', () {
      expect(parseExpressionCue(payload(kind: 'emotion'))!.kind, 'emotion');
      expect(parseExpressionCue(payload(kind: 'motion'))!.kind, 'motion');
      expect(parseExpressionCue(payload(kind: 'vfx'))!.kind, 'vfx');
    });
  });

  group('parseExpressionCue numeric fields', () {
    test('integer intensity is accepted as a double', () {
      final cue = parseExpressionCue(payload(intensity: 1));
      expect(cue!.intensity, 1.0);
      expect(cue.intensity.runtimeType, double);
      expect(parseExpressionCue(payload(intensity: 0))!.intensity, 0.0);
      expect(parseExpressionCue(payload(intensity: -3))!.intensity, 0.0);
    });

    test('boundary intensities pass through unchanged', () {
      expect(parseExpressionCue(payload(intensity: 0.0))!.intensity, 0.0);
      expect(parseExpressionCue(payload(intensity: 1.0))!.intensity, 1.0);
    });

    test('non-int seq and ts_ms are rejected, including doubles and bools', () {
      expect(parseExpressionCue(payload(seq: 7.0)), isNull);
      expect(parseExpressionCue(payload(tsMs: 1.5)), isNull);
      expect(parseExpressionCue(payload(seq: true)), isNull);
      expect(parseExpressionCue(payload(tsMs: null)), isNull);
    });

    test('negative and zero seq/ts_ms are accepted verbatim', () {
      final cue = parseExpressionCue(payload(seq: 0, tsMs: -5));
      expect(cue!.seq, 0);
      expect(cue.tsMs, -5);
      expect(parseExpressionCue(payload(seq: -2))!.seq, -2);
    });
  });

  group('parseExpressionCue actor handling', () {
    test('matching actor passes and exposes the actor id', () {
      final cue = parseExpressionCue(payload(), actorId: 'pet-1');
      expect(cue!.actorId, 'pet-1');
    });

    test('without an actor filter any string actor is accepted', () {
      expect(
        parseExpressionCue(payload(actorId: 'someone-else'))!.actorId,
        'someone-else',
      );
    });

    test('missing or non-string actor becomes an empty string unfiltered', () {
      expect(parseExpressionCue(payload(actorId: null))!.actorId, '');
      expect(parseExpressionCue(payload(actorId: 9))!.actorId, '');
      expect(
        parseExpressionCue(payload()..remove('actor_id'))!.actorId,
        '',
      );
    });

    test('missing or non-string actor never matches a filter', () {
      expect(
        parseExpressionCue(payload(actorId: null), actorId: 'pet-1'),
        isNull,
      );
      expect(
        parseExpressionCue(payload(actorId: 9), actorId: '9'),
        isNull,
      );
      expect(
        parseExpressionCue(payload()..remove('actor_id'), actorId: ''),
        isNull,
      );
    });

    test('empty-string filter matches only an empty-string actor', () {
      expect(
        parseExpressionCue(payload(actorId: ''), actorId: '')!.actorId,
        '',
      );
      expect(parseExpressionCue(payload(), actorId: ''), isNull);
    });
  });

  group('LipSyncSmoother edge branches', () {
    test('zero decaySeconds freezes decay but still attacks', () {
      final smoother = LipSyncSmoother(decaySeconds: 0);
      expect(smoother.tick(0.8, 1 / 30), 0.8);
      expect(smoother.tick(0.0, 1 / 30), 0.8);
      expect(smoother.tick(0.2, 1 / 30), 0.8);
      expect(smoother.tick(0.9, 1 / 30), 0.9);
    });

    test('negative decaySeconds never decays below a higher attack', () {
      final smoother = LipSyncSmoother(decaySeconds: -1);
      expect(smoother.tick(0.6, 0.1), 0.6);
      expect(smoother.tick(0.0, 0.1), 0.6);
    });

    test('custom decay rate decays proportionally to dt', () {
      final smoother = LipSyncSmoother(decaySeconds: 0.5);
      expect(smoother.tick(1.0, 0.1), 1.0);
      expect(smoother.tick(0.0, 0.1), closeTo(0.8, 1e-9));
      expect(smoother.tick(0.0, 0.1), closeTo(0.6, 1e-9));
    });

    test('decay clamps at the target instead of overshooting below it', () {
      final smoother = LipSyncSmoother();
      expect(smoother.tick(0.5, 1 / 30), 0.5);
      // A huge dt would overshoot zero decay; it clamps to the 0.3 target.
      expect(smoother.tick(0.3, 10), 0.3);
      expect(smoother.weight, 0.3);
    });

    test('invalid dt values are treated as zero and cannot decay', () {
      final smoother = LipSyncSmoother();
      expect(smoother.tick(0.7, 1 / 30), 0.7);
      expect(smoother.tick(0.0, -1), 0.7);
      expect(smoother.tick(0.0, 0), 0.7);
      expect(smoother.tick(0.0, double.nan), 0.7);
      expect(smoother.tick(0.0, double.infinity), 0.7);
    });

    test('infinite level targets silence and decays', () {
      final smoother = LipSyncSmoother();
      expect(smoother.tick(0.5, 1 / 30), 0.5);
      final after = smoother.tick(double.infinity, 1 / 30);
      expect(after, closeTo(0.5 - 1 / 30 / 0.12, 1e-9));
      expect(after, greaterThanOrEqualTo(0.0));
    });

    test('equal level holds weight and tick returns current weight', () {
      final smoother = LipSyncSmoother();
      final result = smoother.tick(0.4, 1 / 30);
      expect(result, smoother.weight);
      expect(smoother.tick(0.4, 1 / 30), 0.4);
    });

    test('reset returns to silence and the next attack snaps again', () {
      final smoother = LipSyncSmoother();
      smoother.tick(0.9, 1 / 30);
      smoother.reset();
      expect(smoother.weight, 0.0);
      expect(smoother.tick(0.1, 1 / 30), 0.1);
    });
  });
}
