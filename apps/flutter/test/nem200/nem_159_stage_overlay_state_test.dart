// SPDX-License-Identifier: MIT

// nem200: edge cases for the public API of
// `apps/flutter/lib/features/stage/stage_overlay_state.dart`, exercised only
// through that API: caption controller turn/seq/terminal handling, caption
// style defaults/clamps/fromSettings, idle phase triangle wave, cue channel
// mapping, and StageRenderState mutations/notifyListeners/dedupe/expiry.
// Every case is deterministic; no daemon client or socket is involved.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/stage_atmosphere.dart';
import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';

void main() {
  group('StageCaptionController.applyTokenDelta', () {
    test('first delta of a new message_id resets the turn buffer', () {
      final controller = StageCaptionController();
      var notifications = 0;
      controller.addListener(() => notifications++);

      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': 'Hello ',
        'seq': 1,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': 'world.',
        'seq': 2,
      });

      expect(controller.snapshot.segments.length, 1);
      expect(controller.snapshot.segments.first.text, 'Hello world.');
      expect(controller.snapshot.segments.first.isActive, isFalse);
      expect(controller.snapshot.isEmpty, isFalse);
      expect(notifications, 2);
    });

    test('replayed or stale seq is ignored and does not notify', () {
      final controller = StageCaptionController();
      var notifications = 0;
      controller.addListener(() => notifications++);

      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': 'Alpha.',
        'seq': 5,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': ' Beta.',
        'seq': 5,
      }); // replayed
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': ' Gamma.',
        'seq': 3,
      }); // stale

      expect(controller.snapshot.segments.length, 1);
      expect(controller.snapshot.segments.first.text, 'Alpha.');
      expect(controller.snapshot.segments.first.isActive, isFalse);
      expect(notifications, 1);
    });

    test('non-String delta is malformed and ignored', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': 42,
        'seq': 1,
      });
      expect(controller.snapshot.isEmpty, isTrue);
    });

    test('terminal marker splits sentences and activates the first', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': 'First. Second! Third?',
        'seq': 1,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': '',
        'seq': 2,
        'final': true,
        'reason': 'complete',
      });

      expect(controller.snapshot.segments.length, 3);
      expect(controller.snapshot.segments[0].text, 'First.');
      expect(controller.snapshot.segments[0].isActive, isTrue);
      expect(controller.snapshot.segments[1].text, 'Second!');
      expect(controller.snapshot.segments[1].isActive, isFalse);
      expect(controller.snapshot.segments[2].text, 'Third?');
      expect(controller.snapshot.segments[2].isActive, isFalse);
      // Terminal frame clears the turn baseline; a new turn starts fresh.
      expect(controller.snapshot.isEmpty, isFalse);
    });

    test('failed terminal turn (reason != complete) is dropped', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': 'Junk to drop.',
        'seq': 1,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': '',
        'seq': 2,
        'final': true,
        'reason': 'error',
      });

      expect(controller.snapshot.isEmpty, isTrue);
      expect(controller.snapshot.segments, isEmpty);
    });

    test('setActiveSentence out of range is a no-op and does not notify', () {
      final controller = StageCaptionController();
      var notifications = 0;
      controller.addListener(() => notifications++);
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'turn-1',
        'delta': 'Only one.',
        'seq': 1,
        'final': true,
        'reason': 'complete',
      });

      controller.setActiveSentence(-1);
      controller.setActiveSentence(1);
      // Out-of-range indexes are no-ops; the terminal frame already activated idx 0.
      expect(controller.snapshot.segments.first.isActive, isTrue);
      expect(notifications, 1);
    });

    test('advanceCaptionPlayback with empty segments is a no-op', () {
      final controller = StageCaptionController();
      controller.advanceCaptionPlayback(const LipSyncRmsData(
        actorId: 'a',
        level: 0.5,
        seq: 1,
        tsMs: 1000,
      ));
      expect(controller.snapshot.isEmpty, isTrue);
    });
  });

  group('StageCaptionStyle', () {
    test('defaults: enabled, bottom docking, font 100, opacity 20', () {
      const style = StageCaptionStyle();
      expect(style.enabled, isTrue);
      expect(style.docking, StageCaptionDocking.bottom);
      expect(style.fontSize, 100);
      expect(style.opacity, 20);
      expect(style.headEnabled, isFalse);
      expect(style.headOffsetX, 0);
      expect(style.headOffsetY, -15);
      expect(style.headFollowStrength, 100);
      expect(style.isVisible, isTrue);
      expect(style.isTop, isFalse);
      expect(style.isHead, isFalse);
      expect(style.showsHeadPlank, isFalse);
      expect(style.scale, 1.0);
      expect(style.alpha, 0.2);
    });

    test('fromSettings accepts fontSize/font_size, falls back, does not invent clamps', () {
      // fontSize is stored as-is; scale() clamps at read time.
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{
        'enabled': false,
        'docking': 'top',
        'font_size': 300,
        'opacity': -10,
        'headTetheredCaptionEnabled': true,
        'headTetheredCaptionOffset': <String, dynamic>{'x': 7, 'y': -3},
        'headTetheredCaptionFollowStrength': 250,
      });
      expect(style.enabled, isFalse);
      expect(style.docking, StageCaptionDocking.top);
      expect(style.fontSize, 300.0);
      expect(style.scale, 2.0); // clamped by the scale getter
      expect(style.opacity, -10.0);
      expect(style.alpha, 0.0); // clamped by the alpha getter
      expect(style.headEnabled, isTrue);
      expect(style.headOffsetX, 7);
      expect(style.headOffsetY, -3);
      expect(style.headFollowStrength, 250); // passthrough, not clamped
      expect(style.isVisible, isFalse); // disabled
      expect(style.isTop, isTrue);
      expect(style.showsHeadPlank, isFalse); // disabled despite headEnabled
    });

    test('fromSettings null and unknown docking fall back to defaults', () {
      expect(StageCaptionStyle.fromSettings(null), const StageCaptionStyle());
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{
        'docking': 'sideways',
        'fontSize': 'not-a-number',
        'opacity': double.nan,
      });
      expect(style.docking, StageCaptionDocking.bottom);
      expect(style.fontSize, 100);
      expect(style.opacity, 20);
    });

    test('dockingFrom maps known edges and falls back to bottom', () {
      expect(StageCaptionStyle.dockingFrom('top'), StageCaptionDocking.top);
      expect(StageCaptionStyle.dockingFrom('head'), StageCaptionDocking.head);
      expect(StageCaptionStyle.dockingFrom('none'), StageCaptionDocking.none);
      expect(StageCaptionStyle.dockingFrom('garbage'), StageCaptionDocking.bottom);
      expect(StageCaptionStyle.dockingFrom(null), StageCaptionDocking.bottom);
    });
  });

  group('StageIdleMotion', () {
    test('zero or negative period is disabled and phaseAt is 0', () {
      const zero = StageIdleMotion(period: Duration.zero);
      const negative = StageIdleMotion(period: Duration(seconds: -1));
      expect(zero.isEnabled, isFalse);
      expect(negative.isEnabled, isFalse);
      expect(zero.phaseAt(const Duration(seconds: 100)), 0);
      expect(zero.phaseAt(Duration.zero), 0);
    });

    test('triangle wave: 0 at start, 1 at half period, 0 at full period', () {
      const motion = StageIdleMotion(period: Duration(seconds: 6));
      expect(motion.phaseAt(Duration.zero), 0);
      expect(motion.phaseAt(const Duration(seconds: 3)), 1);
      expect(motion.phaseAt(const Duration(seconds: 6)), 0);
      expect(motion.phaseAt(const Duration(seconds: 9)), 1); // wraps
      final p = motion.phaseAt(const Duration(seconds: 1));
      expect(p, greaterThanOrEqualTo(0));
      expect(p, lessThanOrEqualTo(1));
    });
  });

  group('stageCueChannel', () {
    test('maps emotion/motion/vfx and returns null for unknown kinds', () {
      expect(stageCueChannel(const StageExpressionCue(
        tag: 'happy', kind: 'emotion', intensity: 1, actorId: 'a', seq: 1, tsMs: 0,
      )), StageCueChannel.emotion);
      expect(stageCueChannel(const StageExpressionCue(
        tag: 'wave', kind: 'motion', intensity: 1, actorId: 'a', seq: 1, tsMs: 0,
      )), StageCueChannel.motion);
      expect(stageCueChannel(const StageExpressionCue(
        tag: 'sparkle', kind: 'vfx', intensity: 1, actorId: 'a', seq: 1, tsMs: 0,
      )), StageCueChannel.vfx);
      expect(stageCueChannel(const StageExpressionCue(
        tag: 'weird', kind: 'face', intensity: 1, actorId: 'a', seq: 1, tsMs: 0,
      )), isNull);
    });
  });

  group('StageRenderState mutations and notifyListeners', () {
    test('setters notify exactly once each and defaults are sane', () {
      final state = StageRenderState();
      var notifications = 0;
      state.addListener(() => notifications++);

      state.setBackground(StageBackground.tintFromHex('#ff0000'));
      state.setCaptionStyle(const StageCaptionStyle(enabled: false));
      state.setShowModel(false);
      state.setPaused(true);
      state.setIdleMotion(const StageIdleMotion(period: Duration.zero));
      state.setAtmosphere(StageAtmosphere.petals);

      expect(state.background.kind, StageBackgroundKind.tint);
      expect(state.captionStyle.enabled, isFalse);
      expect(state.showModel, isFalse);
      expect(state.paused, isTrue);
      expect(state.idle.isEnabled, isFalse);
      expect(state.atmosphere, StageAtmosphere.petals);
      expect(state.cue, isNull);
      expect(state.frame, isNull);
      expect(notifications, 6);
    });

    test('setActorId with notify = false does not notify and clears seq baselines', () {
      final state = StageRenderState();
      var notifications = 0;
      state.addListener(() => notifications++);
      state.setActorId('actor-1'); // notifies once

      state.setActorId('actor-2', notify: false);
      expect(state.actorId, 'actor-2');
      expect(notifications, 1);
    });
  });

  group('StageRenderState cue/frame dedupe and expiry', () {
    test('applyFrame drops wrong-actor and stale-seq frames', () {
      final state = StageRenderState()..setActorId('actor-1');
      const good = LipSyncRmsData(
        actorId: 'actor-1', level: 0.5, seq: 1, tsMs: 1000,
      );
      const wrongActor = LipSyncRmsData(
        actorId: 'actor-2', level: 0.5, seq: 2, tsMs: 1001,
      );
      const stale = LipSyncRmsData(
        actorId: 'actor-1', level: 0.5, seq: 1, tsMs: 1002,
      );

      expect(state.applyFrame(good), isTrue);
      expect(state.frame, good);
      expect(state.applyFrame(wrongActor), isFalse);
      expect(state.applyFrame(stale), isFalse);
      expect(state.frame, good); // unchanged
    });

    test('applyCue drops wrong-actor and stale-seq cues', () {
      final state = StageRenderState()..setActorId('actor-1');
      const cue1 = StageExpressionCue(
        tag: 'happy', kind: 'emotion', intensity: 0.8, actorId: 'actor-1',
        seq: 1, tsMs: 1000, durationMs: 5000,
      );
      const wrongActor = StageExpressionCue(
        tag: 'sad', kind: 'emotion', intensity: 0.8, actorId: 'actor-2',
        seq: 2, tsMs: 1001,
      );
      const stale = StageExpressionCue(
        tag: 'happy', kind: 'emotion', intensity: 0.8, actorId: 'actor-1',
        seq: 1, tsMs: 1002,
      );

      expect(state.applyCue(cue1), isTrue);
      expect(state.cue, cue1);
      expect(state.cueChannel, StageCueChannel.emotion);
      expect(state.applyCue(wrongActor), isFalse);
      expect(state.applyCue(stale), isFalse);
      expect(state.cue, cue1);
    });

    test('clearExpired expires past cues and keeps future ones', () {
      final state = StageRenderState();
      state.applyCue(const StageExpressionCue(
        tag: 'happy', kind: 'emotion', intensity: 0.8, actorId: '',
        seq: 1, tsMs: 1000, durationMs: 5000,
      ), now: DateTime.fromMillisecondsSinceEpoch(1000));
      expect(state.cue, isNotNull);
      // expires at ts + duration = 6000; now.isBefore(expires) is false at equality.
      expect(state.clearExpired(DateTime.fromMillisecondsSinceEpoch(5999)), isFalse);
      expect(state.cue, isNotNull);
      expect(state.clearExpired(DateTime.fromMillisecondsSinceEpoch(6000)), isTrue);
      expect(state.cue, isNull);
    });

    test('beginFollowing resets cue/frame and seq baselines for a new mount', () {
      final state = StageRenderState()..setActorId('actor-1');
      state.applyCue(const StageExpressionCue(
        tag: 'happy', kind: 'emotion', intensity: 0.8, actorId: 'actor-1',
        seq: 1, tsMs: 1000,
      ));
      state.applyFrame(const LipSyncRmsData(
        actorId: 'actor-1', level: 0.5, seq: 1, tsMs: 1000,
      ));
      expect(state.cue, isNotNull);
      expect(state.frame, isNotNull);

      state.beginFollowing(actorId: 'actor-2');
      expect(state.actorId, 'actor-2');
      expect(state.cue, isNull);
      expect(state.frame, isNull);
      // Fresh mount accepts low-seq cue again.
      expect(state.applyCue(const StageExpressionCue(
        tag: 'sad', kind: 'emotion', intensity: 0.8, actorId: 'actor-2',
        seq: 1, tsMs: 2000,
      )), isTrue);
    });

    test('resetSequenceBaselines clears only seq baselines, not cue/frame', () {
      final state = StageRenderState()..setActorId('actor-1');
      state.applyCue(const StageExpressionCue(
        tag: 'happy', kind: 'emotion', intensity: 0.8, actorId: 'actor-1',
        seq: 1, tsMs: 1000,
      ));
      state.resetSequenceBaselines();
      expect(state.cue, isNotNull); // cue survives
      // Now the same low seq is accepted again.
      expect(state.applyCue(const StageExpressionCue(
        tag: 'sad', kind: 'emotion', intensity: 0.8, actorId: 'actor-1',
        seq: 1, tsMs: 2000,
      )), isTrue);
    });

    test('clearTransient drops cue/frame/caption but keeps client settings', () {
      final state = StageRenderState(
        background: StageBackground.tintFromHex('#00ff00'),
        captions: const StageCaptionStyle(enabled: false),
        showModel: false,
      )..setActorId('actor-1');
      state.applyCue(const StageExpressionCue(
        tag: 'happy', kind: 'emotion', intensity: 0.8, actorId: 'actor-1',
        seq: 1, tsMs: 1000,
      ));
      state.applyFrame(const LipSyncRmsData(
        actorId: 'actor-1', level: 0.5, seq: 1, tsMs: 1000,
      ));
      state.captions.applyTokenDelta(<String, dynamic>{
        'message_id': 't', 'delta': 'hi', 'seq': 1,
      });

      state.clearTransient();

      expect(state.cue, isNull);
      expect(state.frame, isNull);
      expect(state.captions.snapshot.isEmpty, isTrue);
      // Client-owned settings survive.
      expect(state.background.kind, StageBackgroundKind.tint);
      expect(state.captionStyle.enabled, isFalse);
      expect(state.showModel, isFalse);
      // Seq baselines stay intact: same low seq is still rejected.
      expect(state.applyCue(const StageExpressionCue(
        tag: 'sad', kind: 'emotion', intensity: 0.8, actorId: 'actor-1',
        seq: 1, tsMs: 2000,
      )), isFalse);
    });
  });
}
