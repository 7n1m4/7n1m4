// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/presence_event_state.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';

void main() {
  group('StageRenderState emotion cue expiry (no timers)', () {
    test('durationMs sets active cue; clearExpired clears it once elapsed', () {
      final state = StageRenderState(actorId: 'character-7');
      final base = DateTime(2026, 1, 1, 12, 0, 0);

      const cue = StageExpressionCue(
        tag: 'joy',
        kind: 'emotion',
        intensity: 0.8,
        actorId: 'character-7',
        seq: 1,
        tsMs: 1700000000000,
        durationMs: 5000,
      );

      expect(state.applyCue(cue, now: base), isTrue);
      expect(state.cue, equals(cue));
      expect(
        state.cueExpiresAt,
        equals(base.add(const Duration(milliseconds: 5000))),
      );
      expect(state.cueChannel, equals(StageCueChannel.emotion));

      // Before expiry: nothing changes, no timer is installed.
      expect(
        state.clearExpired(base.add(const Duration(milliseconds: 4999))),
        isFalse,
      );
      expect(state.cue, equals(cue));
      expect(state.cueExpiresAt, isNotNull);

      // After expiry on the caller's clock: cue dropped.
      expect(
        state.clearExpired(base.add(const Duration(milliseconds: 5001))),
        isTrue,
      );
      expect(state.cue, isNull);
      expect(state.cueExpiresAt, isNull);
      expect(state.cueChannel, isNull);

      state.dispose();
    });
  });

  group('StageRenderState actor filtering', () {
    test('accepts matching / default / empty actor; ignores mismatched actor', () {
      // Matching actor is accepted.
      final matched = StageRenderState(actorId: 'character-7');
      expect(
        matched.applyCue(
          const StageExpressionCue(
            tag: 'joy',
            kind: 'emotion',
            intensity: 0.8,
            actorId: 'character-7',
            seq: 1,
            tsMs: 1700000000000,
          ),
        ),
        isTrue,
      );
      expect(matched.cue, isNotNull);
      matched.dispose();

      // Default (no actorId set): any cue actor accepted.
      final open = StageRenderState();
      expect(
        open.applyCue(
          const StageExpressionCue(
            tag: 'joy',
            kind: 'emotion',
            intensity: 0.8,
            actorId: 'anyone',
            seq: 1,
            tsMs: 1700000000000,
          ),
        ),
        isTrue,
      );
      expect(open.cue, isNotNull);
      open.dispose();

      // Empty actor matches empty actor.
      final empty = StageRenderState(actorId: '');
      expect(
        empty.applyCue(
          const StageExpressionCue(
            tag: 'joy',
            kind: 'emotion',
            intensity: 0.8,
            actorId: '',
            seq: 1,
            tsMs: 1700000000000,
          ),
        ),
        isTrue,
      );
      expect(empty.cue, isNotNull);
      empty.dispose();

      // Mismatched actor is dropped.
      final mismatched = StageRenderState(actorId: 'character-7');
      expect(
        mismatched.applyCue(
          const StageExpressionCue(
            tag: 'joy',
            kind: 'emotion',
            intensity: 0.8,
            actorId: 'other',
            seq: 2,
            tsMs: 1700000000000,
          ),
        ),
        isFalse,
      );
      expect(mismatched.cue, isNull);
      mismatched.dispose();
    });
  });

  group('StageRenderState motion/VFX channel independence', () {
    test('motion and vfx cues track their own channel without corrupting emotion', () {
      final state = StageRenderState(actorId: 'character-7');

      const emotion = StageExpressionCue(
        tag: 'joy',
        kind: 'emotion',
        intensity: 0.8,
        actorId: 'character-7',
        seq: 1,
        tsMs: 1700000000000,
      );
      expect(state.applyCue(emotion), isTrue);
      expect(state.cue?.kind, equals('emotion'));
      expect(state.cueChannel, equals(StageCueChannel.emotion));
      expect(state.cue?.isNonFacial, isFalse);

      const motion = StageExpressionCue(
        tag: 'wave',
        kind: 'motion',
        intensity: 0.6,
        actorId: 'character-7',
        seq: 2,
        tsMs: 1700000001000,
      );
      expect(state.applyCue(motion), isTrue);
      expect(state.cue?.kind, equals('motion'));
      expect(state.cueChannel, equals(StageCueChannel.motion));
      expect(state.cue?.isNonFacial, isTrue);
      expect(state.cue?.isMotion, isTrue);

      const vfx = StageExpressionCue(
        tag: 'sparkle',
        kind: 'vfx',
        intensity: 0.4,
        actorId: 'character-7',
        seq: 3,
        tsMs: 1700000002000,
      );
      expect(state.applyCue(vfx), isTrue);
      expect(state.cue?.kind, equals('vfx'));
      expect(state.cueChannel, equals(StageCueChannel.vfx));
      expect(state.cue?.isNonFacial, isTrue);
      expect(state.cue?.isMotion, isFalse);

      // Re-applying emotion restores the emotion channel cleanly.
      const emotionAgain = StageExpressionCue(
        tag: 'joy',
        kind: 'emotion',
        intensity: 0.8,
        actorId: 'character-7',
        seq: 4,
        tsMs: 1700000003000,
      );
      expect(state.applyCue(emotionAgain), isTrue);
      expect(state.cue?.kind, equals('emotion'));
      expect(state.cueChannel, equals(StageCueChannel.emotion));

      state.dispose();
    });
  });

  group('PresenceEventState presence.changed transitions', () {
    test('parses awake/away/locked transitions and status payloads cleanly', () {
      final state = PresenceEventState();

      expect(
        state.applyPayload(
          const PresenceChangedData(
            subject: 'user-1',
            state: 'awake',
            seq: 1,
            tsMs: 1000,
          ),
        ),
        isTrue,
      );
      expect(state.snapshot.presenceOf('user-1')?.state, equals('awake'));
      expect(state.snapshot.presenceOf('user-1')?.seq, equals(1));

      expect(
        state.applyPayload(
          const PresenceChangedData(
            subject: 'user-1',
            state: 'away',
            seq: 2,
            tsMs: 2000,
          ),
        ),
        isTrue,
      );
      expect(state.snapshot.presenceOf('user-1')?.state, equals('away'));

      expect(
        state.applyPayload(
          const PresenceChangedData(
            subject: 'user-1',
            state: 'locked',
            seq: 3,
            tsMs: 3000,
          ),
        ),
        isTrue,
      );
      expect(state.snapshot.presenceOf('user-1')?.state, equals('locked'));

      // Stale replay is dropped without corrupting state.
      expect(
        state.applyPayload(
          const PresenceChangedData(
            subject: 'user-1',
            state: 'awake',
            seq: 2,
            tsMs: 1500,
          ),
        ),
        isFalse,
      );
      expect(state.snapshot.presenceOf('user-1')?.state, equals('locked'));

      // Coarse health from status.changed.
      expect(
        state.applyPayload(
          const StatusChangedData(
            coreAvailable: true,
            storeAvailable: true,
            storeHealth: 'ok',
            seq: 10,
            tsMs: 4000,
          ),
        ),
        isTrue,
      );
      expect(state.snapshot.coreHealth?.coreAvailable, isTrue);
      expect(state.snapshot.coreHealth?.storeHealth, equals('ok'));

      // Malformed payloads return false.
      expect(state.applyPayload(<String, dynamic>{'not': 'a payload'}), isFalse);
      expect(state.applyPayload(null), isFalse);

      state.clear();
      expect(state.snapshot.isEmpty, isTrue);
    });
  });

  group('StageRenderState clear and reset', () {
    test('clearTransient and beginFollowing drop active cues and frame cleanly', () {
      final state = StageRenderState(actorId: 'character-7');

      expect(
        state.applyCue(
          const StageExpressionCue(
            tag: 'joy',
            kind: 'emotion',
            intensity: 0.8,
            actorId: 'character-7',
            seq: 1,
            tsMs: 1700000000000,
            durationMs: 5000,
          ),
          now: DateTime(2026, 1, 1, 12, 0, 0),
        ),
        isTrue,
      );
      expect(state.cue, isNotNull);

      state.applyFrame(
        const LipSyncRmsData(
          actorId: 'character-7',
          level: 0.5,
          seq: 1,
          tsMs: 1700000000000,
        ),
      );
      expect(state.frame, isNotNull);

      state.clearTransient();
      expect(state.cue, isNull);
      expect(state.cueExpiresAt, isNull);
      expect(state.frame, isNull);
      expect(state.caption.isEmpty, isTrue);

      // clearTransient keeps sequence baselines intact: replaying seq 1 is dropped.
      expect(
        state.applyCue(
          const StageExpressionCue(
            tag: 'joy',
            kind: 'emotion',
            intensity: 0.8,
            actorId: 'character-7',
            seq: 1,
            tsMs: 1700000000000,
          ),
        ),
        isFalse,
      );
      expect(state.cue, isNull);

      // beginFollowing resets cue/frame and sequence baselines for a new mount.
      state.beginFollowing(actorId: 'character-7');
      expect(state.cue, isNull);
      expect(state.frame, isNull);

      // After reset, the same low seq is accepted again (fresh mount).
      expect(
        state.applyCue(
          const StageExpressionCue(
            tag: 'joy',
            kind: 'emotion',
            intensity: 0.8,
            actorId: 'character-7',
            seq: 1,
            tsMs: 1700000000000,
          ),
        ),
        isTrue,
      );
      expect(state.cue, isNotNull);

      state.dispose();
    });
  });

  group('StageRenderState repeated identical cue updates', () {
    test('keeps state consistent and bounded', () {
      final state = StageRenderState(actorId: 'character-7');

      const cue1 = StageExpressionCue(
        tag: 'joy',
        kind: 'emotion',
        intensity: 0.8,
        actorId: 'character-7',
        seq: 1,
        tsMs: 1700000000000,
      );

      expect(state.applyCue(cue1), isTrue);
      expect(state.cue, equals(cue1));

      // Identical repeated cue (same seq) is dropped; state unchanged.
      expect(state.applyCue(cue1), isFalse);
      expect(state.cue, equals(cue1));

      // Newer seq accepted.
      const cue2 = StageExpressionCue(
        tag: 'calm',
        kind: 'emotion',
        intensity: 0.4,
        actorId: 'character-7',
        seq: 2,
        tsMs: 1700000001000,
      );
      expect(state.applyCue(cue2), isTrue);
      expect(state.cue, equals(cue2));

      // Stale seq replayed after newer cue is dropped.
      expect(state.applyCue(cue1), isFalse);
      expect(state.cue, equals(cue2));

      // Only one cue at a time (bounded).
      expect(state.cue, isNotNull);
      expect(state.cue?.tag, equals('calm'));

      state.dispose();
    });
  });
}
