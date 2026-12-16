// SPDX-License-Identifier: MIT
// W247: uncovered branches in stage_overlay_state.dart — head anchor,
// showModel/idle setters, idle/paused phase, caption-style defaults,
// segment-index guards, whitespace phonetic weight, notify flag,
// and the binding's null-unsubscribe dispose guard.

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/features/stage/head_tethered_caption.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';

import '../support/fakes.dart';

void main() {
  group('StageRenderState head anchor / showModel / idle setters', () {
    late StageRenderState state;
    var notifications = 0;

    setUp(() {
      state = StageRenderState();
      notifications = 0;
      state.addListener(() => notifications++);
    });
    tearDown(() => state.dispose());

    test('defaults: idle enabled, model shown, no head anchor', () {
      expect(state.idle.isEnabled, isTrue);
      expect(state.idle.period, const Duration(seconds: 6));
      expect(state.showModel, isTrue);
      expect(state.headAnchor, isNull);
      expect(state.idlePhase, 0);
      expect(notifications, 0);
    });

    test('setHeadAnchor(null) and value each notify exactly once', () {
      state.setHeadAnchor(null);
      expect(notifications, 1);
      expect(state.headAnchor, isNull);

      const anchor = ModelHeadAnchor(position: Offset(120, 40), yaw: 0.5);
      state.setHeadAnchor(anchor);
      expect(notifications, 2);
      expect(state.headAnchor, same(anchor));
      expect(state.headAnchor!.position, const Offset(120, 40));
      expect(state.headAnchor!.yaw, 0.5);

      state.setHeadAnchor(null);
      expect(notifications, 3);
      expect(state.headAnchor, isNull);
    });

    test('setShowModel toggles and notifies per call', () {
      state.setShowModel(false);
      expect(state.showModel, isFalse);
      expect(notifications, 1);
      state.setShowModel(true);
      expect(state.showModel, isTrue);
      expect(notifications, 2);
    });

    test('setIdleMotion replaces motion and notifies; phase follows period', () {
      const motion = StageIdleMotion(period: Duration(seconds: 4));
      state.setIdleMotion(motion);
      expect(notifications, 1);
      expect(state.idle, same(motion));
      expect(state.idle.isEnabled, isTrue);

      state.tickAmbient(const Duration(seconds: 1)); // quarter period -> 0.5
      expect(state.idlePhase, 0.5);
      expect(notifications, 2);
    });

    test('zero-period idle is disabled and phase stays 0 after tick', () {
      const motion = StageIdleMotion(period: Duration.zero);
      expect(motion.isEnabled, isFalse);
      state.setIdleMotion(motion);
      state.tickAmbient(const Duration(seconds: 3));
      expect(state.idlePhase, 0);
      expect(state.ambientElapsed, const Duration(seconds: 3));
    });

    test('paused state forces idlePhase 0 despite elapsed tick', () {
      state.tickAmbient(const Duration(seconds: 3)); // half of 6s -> phase 1
      expect(state.idlePhase, 1.0);
      state.setPaused(true);
      expect(state.paused, isTrue);
      expect(state.idlePhase, 0);
    });

    test('setActorId with notify:false changes actor silently, notify:true notifies', () {
      state.setActorId('pet-1', notify: false);
      expect(state.actorId, 'pet-1');
      expect(notifications, 0);

      state.setActorId('pet-2');
      expect(state.actorId, 'pet-2');
      expect(notifications, 1);

      state.setActorId(null);
      expect(state.actorId, isNull);
      expect(notifications, 2);
    });
  });

  group('StageCaptionStyle.fromSettings', () {
    test('null settings -> default style values', () {
      const style = StageCaptionStyle();
      final fromNull = StageCaptionStyle.fromSettings(null);
      expect(fromNull.enabled, style.enabled);
      expect(fromNull.docking, style.docking);
      expect(fromNull.fontSize, style.fontSize);
      expect(fromNull.opacity, style.opacity);
      expect(fromNull.headEnabled, isFalse);
      expect(fromNull.headOffsetX, 0);
      expect(fromNull.headOffsetY, -15);
      expect(fromNull.headFollowStrength, 100);
      expect(fromNull.scale, 1.0);
      expect(fromNull.alpha, 0.2);
      expect(fromNull.isVisible, isTrue);
      expect(fromNull.isTop, isFalse);
      expect(fromNull.isHead, isFalse);
    });

    test('empty map -> defaults with bottom docking fallback', () {
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{});
      expect(style.enabled, isTrue); // non-bool/missing -> enabled
      expect(style.docking, StageCaptionDocking.bottom);
      expect(style.fontSize, 100);
      expect(style.opacity, 20);
    });
  });

  group('StageCaptionController guards and whitespace weight', () {
    late StageCaptionController controller;
    var notifications = 0;

    setUp(() {
      controller = StageCaptionController();
      notifications = 0;
      controller.addListener(() => notifications++);
    });
    tearDown(() => controller.dispose());

    test('setActiveSentence(-1) and (>= length) are no-ops, no notify', () {
      controller.setSegments(const <CaptionSegment>[
        CaptionSegment(text: 'one'),
        CaptionSegment(text: 'two', isActive: true),
      ]);
      expect(notifications, 1);

      controller.setActiveSentence(-1);
      controller.setActiveSentence(2);
      controller.setActiveSentence(99);
      expect(notifications, 1, reason: 'OOB guards return before notify');
      expect(controller.snapshot.segments.map((s) => s.isActive).toList(),
          <bool>[false, true],
          reason: 'active segment unchanged by guarded calls');

      controller.setActiveSentence(0);
      expect(notifications, 2);
      expect(controller.snapshot.segments.map((s) => s.isActive).toList(),
          <bool>[true, false]);
    });

    test('whitespace-only segment weighs 1 unit: playback advances past it on anchoring frame', () {
      controller.setSegments(const <CaptionSegment>[
        CaptionSegment(text: '   ', isActive: true),
        CaptionSegment(text: 'second sentence here'),
      ]);
      notifications = 0;
      // Anchoring frame: elapsed = 50ms window. A whitespace segment's
      // phonetic weight floors at 1 (=50ms), so 50 is NOT < 50 and the
      // highlight advances to segment 1. A 1-word segment (weight 1.3,
      // 65ms) would still be active at the same frame (checked below).
      controller.advanceCaptionPlayback(
        const LipSyncRmsData(actorId: 'pet-1', level: 0.5, seq: 1, tsMs: 1000),
      );
      expect(controller.snapshot.segments[0].isActive, isFalse);
      expect(controller.snapshot.segments[1].isActive, isTrue);
      expect(notifications, 1);
    });

    test('single Latin word segment (weight 1.3) stays active on anchoring frame', () {
      controller.setSegments(const <CaptionSegment>[
        CaptionSegment(text: 'hello', isActive: true),
        CaptionSegment(text: 'second sentence here'),
      ]);
      notifications = 0;
      controller.advanceCaptionPlayback(
        const LipSyncRmsData(actorId: 'pet-1', level: 0.5, seq: 1, tsMs: 1000),
      );
      expect(controller.snapshot.segments[0].isActive, isTrue);
      expect(controller.snapshot.segments[1].isActive, isFalse);
      expect(notifications, 0, reason: 'no target change -> no notify');
    });
  });

  group('StageRenderStateBinding double dispose', () {
    test('second dispose is a no-op via null-unsubscribe guard', () async {
      final client = FakeChatClient();
      final state = StageRenderState();
      final binding = StageRenderStateBinding(client: client, state: state);
      addTearDown(state.dispose);
      addTearDown(client.dispose);

      expect(binding.isBound, isTrue);
      expect(client.listeners, hasLength(1));

      await binding.dispose();
      expect(binding.isBound, isFalse);
      expect(client.listeners, isEmpty);

      // Guard branch: _unsubscribe already null -> early return, no throw,
      // and the remover is not invoked again.
      await binding.dispose();
      expect(binding.isBound, isFalse);
      expect(client.listeners, isEmpty);
    });
  });
}

