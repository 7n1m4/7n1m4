// SPDX-License-Identifier: GPL-3.0-or-later

// Focused, hermetic coverage of the caption overlay and its accumulator.
// No daemon client, sockets, assets or platform channels are involved: the
// widget renders a snapshot and the accumulator consumes plain maps.

import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/features/stage/stage_caption_overlay.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/navigation/navigation_shell.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';

import 'support/fakes.dart';

class _DelayedStageClient extends FakeChatClient {
  final started = Completer<void>();
  final release = Completer<void>();
  bool subscribed = false;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    subscribed = action == 'event.subscribe';
    if (!started.isCompleted) {
      started.complete();
      await release.future;
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  }
}

void main() {
  group('StageCaptionController', () {
    test(
      'deltas accumulate per message id and the final marker keeps text',
      () {
        final controller = StageCaptionController();
        controller.applyTokenDelta(<String, dynamic>{
          'message_id': 'm1',
          'delta': 'Hello ',
          'seq': 1,
        });
        controller.applyTokenDelta(<String, dynamic>{
          'message_id': 'm1',
          'delta': 'world',
          'seq': 2,
        });
        expect(controller.snapshot.segments.single.text, 'Hello world');

        controller.applyTokenDelta(<String, dynamic>{
          'message_id': 'm1',
          'delta': '',
          'final': true,
          'seq': 3,
        });
        expect(controller.snapshot.segments.single.text, 'Hello world');
      },
    );

    test('interleaved deltas reset to the latest message id', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'A',
        'seq': 1,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm2',
        'delta': 'B',
        'seq': 2,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'C',
        'seq': 3,
      });
      expect(
        controller.snapshot.segments.map((segment) => segment.text).toList(),
        <String>['C'],
      );
    });

    test('a new turn replaces the buffer; replays and junk are ignored', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'old',
        'seq': 4,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'old',
        'seq': 4,
      });
      expect(controller.snapshot.segments.single.text, 'old');
      controller.applyTokenDelta(<String, dynamic>{'delta': 7, 'seq': 5});
      expect(controller.snapshot.segments.single.text, 'old');

      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm2',
        'delta': 'new',
        'seq': 6,
      });
      expect(controller.snapshot.segments.single.text, 'new');
      controller.clear();
      expect(controller.snapshot.isEmpty, isTrue);
    });

    test('cleared caption accepts a fresh turn after stale frames', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'mA',
        'delta': 'stale A',
        'seq': 1,
      });
      controller.clear();
      expect(controller.snapshot.isEmpty, isTrue);

      // Replay of the cleared turn, then a fresh turn reusing the seq space.
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'mA',
        'delta': 'stale A',
        'seq': 1,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'mB',
        'delta': 'fresh B',
        'seq': 2,
      });
      expect(
        controller.snapshot.segments.map((segment) => segment.text).toList(),
        <String>['fresh B'],
      );
    });

    test('every public mutation notifies listeners', () {
      final controller = StageCaptionController();
      var notifications = 0;
      controller.addListener(() => notifications++);
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'text',
        'seq': 1,
      });
      controller.setSpeaker('Anima');
      controller.setSegments(const <CaptionSegment>[
        CaptionSegment(text: 'one'),
        CaptionSegment(text: 'two'),
      ]);
      controller.setActiveSentence(1);
      controller.clear();
      expect(notifications, 5);
    });

    LipSyncRmsData frame(int seq) => LipSyncRmsData(
      actorId: 'pet-1',
      level: 0.5,
      seq: seq,
      tsMs: 1700000000000 + seq * 50,
    );

    test(
      'the final marker splits buffered text into sentences, first active',
      () {
        final controller = StageCaptionController();
        controller.applyTokenDelta(<String, dynamic>{
          'message_id': 'm1',
          'delta': 'Hello. 世界！How?',
          'seq': 1,
        });
        expect(
          controller.snapshot.segments.single.text,
          'Hello. 世界！How?',
          reason: 'per-delta splitting would flicker as punctuation arrives',
        );
        expect(controller.snapshot.segments.single.isActive, isFalse);

        controller.applyTokenDelta(<String, dynamic>{
          'message_id': 'm1',
          'delta': '',
          'final': true,
          'seq': 2,
        });
        expect(
          controller.snapshot.segments.map((segment) => segment.text).toList(),
          <String>['Hello.', '世界！', 'How?'],
        );
        expect(
          controller.snapshot.segments
              .map((segment) => segment.isActive)
              .toList(),
          <bool>[true, false, false],
        );
      },
    );

    test('an unterminated tail is still a sentence', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'One! two',
        'seq': 1,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': '',
        'final': true,
        'seq': 2,
      });
      expect(
        controller.snapshot.segments.map((segment) => segment.text).toList(),
        <String>['One!', 'two'],
      );
    });

    test('accepted RMS frames advance the active sentence', () {
      final state = StageRenderState(actorId: 'pet-1');
      addTearDown(state.dispose);
      state.captions.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'One. Two. Three.',
        'seq': 1,
      });
      state.captions.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': '',
        'final': true,
        'seq': 2,
      });
      // Equal phonetic weights: 1.3 units * 50ms = 65ms per sentence.
      state.applyFrame(frame(10)); // 50ms
      expect(
        state.caption.segments.map((segment) => segment.isActive).toList(),
        <bool>[true, false, false],
      );
      state.applyFrame(frame(11)); // 100ms
      expect(
        state.caption.segments.map((segment) => segment.isActive).toList(),
        <bool>[false, true, false],
      );
      state.applyFrame(frame(12)); // 150ms
      expect(
        state.caption.segments.map((segment) => segment.isActive).toList(),
        <bool>[false, false, true],
      );
    });

    test('CJK sentences hold the first highlight longer than Latin ones', () {
      StageCaptionController caption(String text) {
        final controller = StageCaptionController();
        controller.applyTokenDelta(<String, dynamic>{
          'message_id': 'm1',
          'delta': text,
          'seq': 1,
        });
        controller.applyTokenDelta(<String, dynamic>{
          'message_id': 'm1',
          'delta': '',
          'final': true,
          'seq': 2,
        });
        return controller;
      }

      final cjk = caption('你好！世界？');
      final latin = caption('One. Two.');
      // Same real elapsed time for both: the Latin pair has moved on while
      // the CJK pair is still on its first sentence. This pins the relative
      // weighting without hardcoding the heuristic constants.
      for (final controller in <StageCaptionController>[cjk, latin]) {
        controller.advanceCaptionPlayback(frame(10));
        controller.advanceCaptionPlayback(frame(11));
      }
      expect(cjk.snapshot.segments.map((s) => s.isActive).toList(), <bool>[
        true,
        false,
      ]);
      expect(latin.snapshot.segments.map((s) => s.isActive).toList(), <bool>[
        false,
        true,
      ]);
    });

    test('consecutive terminators stay inside one sentence', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'Wow!!! Really?',
        'seq': 1,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': '',
        'final': true,
        'seq': 2,
      });
      expect(controller.snapshot.segments.map((s) => s.text).toList(), <String>[
        'Wow!!!',
        'Really?',
      ]);
    });

    test('cancelled and error finals drop the partial turn', () {
      for (final reason in <String>['cancelled', 'error']) {
        final controller = StageCaptionController();
        controller.applyTokenDelta(<String, dynamic>{
          'message_id': 'm1',
          'delta': 'Partial.',
          'seq': 1,
        });
        controller.applyTokenDelta(<String, dynamic>{
          'message_id': 'm1',
          'delta': '',
          'final': true,
          'reason': reason,
          'seq': 2,
        });
        expect(controller.snapshot.segments, isEmpty, reason: reason);
      }
    });

    test('a new message id or clear resets the frame baseline', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'One. Two. Three.',
        'seq': 1,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': '',
        'final': true,
        'seq': 2,
      });
      controller.advanceCaptionPlayback(frame(1));
      controller.advanceCaptionPlayback(frame(3));
      expect(
        controller.snapshot.segments.map((s) => s.isActive).toList(),
        <bool>[false, false, true],
      );

      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm2',
        'delta': 'Alpha. Beta.',
        'seq': 4,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm2',
        'delta': '',
        'final': true,
        'seq': 5,
      });
      expect(controller.snapshot.segments.map((s) => s.text).toList(), <String>[
        'Alpha.',
        'Beta.',
      ]);
      controller.advanceCaptionPlayback(frame(100));
      expect(
        controller.snapshot.segments.map((s) => s.isActive).toList(),
        <bool>[true, false],
        reason: 'a new turn must not inherit the previous playback clock',
      );

      controller.clear();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm3',
        'delta': 'Gamma. Delta.',
        'seq': 6,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm3',
        'delta': '',
        'final': true,
        'seq': 7,
      });
      controller.advanceCaptionPlayback(frame(500));
      expect(
        controller.snapshot.segments.map((s) => s.isActive).toList(),
        <bool>[true, false],
      );
    });

    test('without RMS frames the first sentence stays highlighted', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'First. Second.',
        'seq': 1,
      });
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': '',
        'final': true,
        'seq': 2,
      });
      expect(
        controller.snapshot.segments.map((s) => s.isActive).toList(),
        <bool>[true, false],
      );
    });
  });

  group('StageCaptionStyle', () {
    test(
      'daemon camelCase caption settings map to scale, alpha and docking',
      () {
        final style = StageCaptionStyle.fromSettings(<String, dynamic>{
          'docking': 'top',
          'fontSize': 150,
          'opacity': 40,
        });
        expect(style.docking, StageCaptionDocking.top);
        expect(style.isTop, isTrue);
        expect(style.scale, 1.5);
        expect(style.alpha, 0.4);
      },
    );

    test(
      'legacy snake_case caption settings still map when camelCase is absent',
      () {
        final style = StageCaptionStyle.fromSettings(<String, dynamic>{
          'docking': 'top',
          'font_size': 150,
          'opacity': 40,
        });
        expect(style.scale, 1.5);
        expect(style.alpha, 0.4);
        expect(style.isTop, isTrue);
        expect(
          StageCaptionStyle.fromSettings(<String, dynamic>{
            'fontSize': 90,
            'font_size': 150,
          }).scale,
          0.9,
        );
      },
    );

    test('the captions enabled switch hides the overlay independently', () {
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{
        'enabled': false,
        'docking': 'top',
      });
      expect(style.enabled, isFalse);
      expect(style.isVisible, isFalse);
      expect(
        StageCaptionStyle.fromSettings(<String, dynamic>{'enabled': true})
            .isVisible,
        isTrue,
      );
      expect(
        StageCaptionStyle.fromSettings(<String, dynamic>{'enabled': 'false'})
            .enabled,
        isTrue,
        reason: 'a malformed switch must not hide captions',
      );
    });

    test('the daemon enabled flag hides captions even when docking is set', () {
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{
        'enabled': false,
        'docking': 'bottom',
        'opacity': 50,
      });
      expect(style.enabled, isFalse);
      expect(style.isVisible, isFalse);
      expect(style.alpha, 0.5);
    });

    test('a missing enabled flag leaves captions on', () {
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{
        'docking': 'bottom',
      });
      expect(style.enabled, isTrue);
      expect(style.isVisible, isTrue);
    });

    test('malformed docking values fall back to bottom', () {
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{
        'docking': 'nonsense',
        'font_size': 'big',
        'fontSize': 'big',
        'opacity': null,
      });
      expect(style.docking, StageCaptionDocking.bottom);
      expect(style.scale, 1.0);
      expect(style.alpha, 0.2, reason: 'the shared caption opacity default');
      expect(
        StageCaptionStyle.dockingFrom('nonsense'),
        StageCaptionDocking.bottom,
      );
      expect(
        const StageCaptionStyle(docking: StageCaptionDocking.none).isVisible,
        isFalse,
      );
    });

    test('the head docking edge and head-tether settings map', () {
      expect(StageCaptionStyle.dockingFrom('head'), StageCaptionDocking.head);
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{
        'docking': 'head',
        'headTetheredCaptionEnabled': true,
        'headTetheredCaptionOffset': <String, dynamic>{'x': 8, 'y': -40},
        'headTetheredCaptionFollowStrength': 65,
      });
      expect(style.isHead, isTrue);
      expect(style.showsHeadPlank, isTrue);
      expect(style.headOffsetX, 8);
      expect(style.headOffsetY, -40);
      expect(style.headFollowStrength, 65);
      // The head-tether switch is independent of the docking edge.
      expect(
        const StageCaptionStyle(headEnabled: true).showsHeadPlank,
        isTrue,
      );
      expect(
        const StageCaptionStyle(docking: StageCaptionDocking.none)
            .showsHeadPlank,
        isFalse,
      );
      expect(
        const StageCaptionStyle(enabled: false, headEnabled: true)
            .showsHeadPlank,
        isFalse,
      );
      // Malformed head values keep the daemon defaults, never zeros.
      final malformed = StageCaptionStyle.fromSettings(<String, dynamic>{
        'headTetheredCaptionEnabled': 'yes',
        'headTetheredCaptionOffset': 'left',
        'headTetheredCaptionFollowStrength': 'hard',
      });
      expect(malformed.headEnabled, isFalse);
      expect(malformed.headOffsetX, 0);
      expect(malformed.headOffsetY, -15);
      expect(malformed.headFollowStrength, 100);
    });
  });

  group('StageCaptionOverlay widget', () {
    Future<void> pumpOverlay(
      WidgetTester tester, {
      required StageCaptionSnapshot caption,
      StageCaptionStyle style = const StageCaptionStyle(),
    }) => tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: StageCaptionOverlay(caption: caption, style: style),
        ),
      ),
    );

    testWidgets('hidden or empty captions paint nothing', (tester) async {
      await pumpOverlay(
        tester,
        caption: const StageCaptionSnapshot(speakerText: 'Anima'),
        style: const StageCaptionStyle(docking: StageCaptionDocking.none),
      );
      expect(find.byType(Text), findsNothing);

      await pumpOverlay(tester, caption: const StageCaptionSnapshot());
      expect(find.byType(Text), findsNothing);
    });

    testWidgets('speaker nameplate renders when there are no segments', (
      tester,
    ) async {
      await pumpOverlay(
        tester,
        caption: const StageCaptionSnapshot(speakerText: 'Anima'),
      );
      // The nameplate and the (speaker-only) body both render the name.
      expect(find.text('Anima'), findsNWidgets(2));
    });

    testWidgets('active segment is bold and takes a valid accent', (
      tester,
    ) async {
      await pumpOverlay(
        tester,
        caption: const StageCaptionSnapshot(
          segments: <CaptionSegment>[
            CaptionSegment(text: 'first'),
            CaptionSegment(text: 'second', color: '#FF0000', isActive: true),
          ],
        ),
      );
      final first = tester.widget<Text>(find.text('first'));
      final active = tester.widget<Text>(find.text('second'));
      expect(first.style?.fontWeight, FontWeight.w500);
      expect(active.style?.fontWeight, FontWeight.w700);
      expect(active.style?.color, const Color(0xFFFF0000));
    });

    testWidgets('a malformed accent is never invented', (tester) async {
      await pumpOverlay(
        tester,
        caption: const StageCaptionSnapshot(
          segments: <CaptionSegment>[
            CaptionSegment(text: 'bad', color: 'not-a-color', isActive: true),
          ],
        ),
      );
      final text = tester.widget<Text>(find.text('bad'));
      final scheme = Theme.of(tester.element(find.byType(StageCaptionOverlay)))
          .colorScheme;
      expect(text.style?.color, scheme.onPrimary);
    });

    testWidgets('docking edge and font scale come from the style', (
      tester,
    ) async {
      await pumpOverlay(
        tester,
        caption: const StageCaptionSnapshot(
          segments: <CaptionSegment>[CaptionSegment(text: 'hello')],
        ),
        style: const StageCaptionStyle(
          docking: StageCaptionDocking.top,
          fontSize: 150,
        ),
      );
      final align = tester.widget<Align>(
        find.descendant(
          of: find.byType(StageCaptionOverlay),
          matching: find.byType(Align),
        ),
      );
      expect(align.alignment, Alignment.topCenter);
      final transform = tester.widget<Transform>(
        find.descendant(
          of: find.byType(StageCaptionOverlay),
          matching: find.byType(Transform),
        ),
      );
      expect(transform.transform, isA<Matrix4>());
      expect(transform.transform.getMaxScaleOnAxis(), closeTo(1.5, 1e-9));
    });
  });

  testWidgets('caption toggles preserve the independent head plank', (tester) async {
    final client = FakeChatClient();
    final render = StageRenderState(
      captions: const StageCaptionStyle(
        headEnabled: true,
        headOffsetX: 13,
        headOffsetY: -32,
        headFollowStrength: 65,
      ),
    );
    addTearDown(client.dispose);
    addTearDown(render.dispose);
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: StageScreen(client: client, render: render)),
    ));
    for (final dock in [StageCaptionDocking.none, StageCaptionDocking.bottom]) {
      await tester.tap(find.byIcon(Icons.closed_caption_outlined));
      await tester.pump();
      final style = render.captionStyle;
      expect(style.docking, dock);
      expect(style.showsHeadPlank, isTrue);
      expect(style.headOffsetX, 13);
      expect(style.headOffsetY, -32);
      expect(style.headFollowStrength, 65);
    }
  });

  test('replacement receives captions after a delayed first subscribe', () async {
    final client = _DelayedStageClient();
    final old = StageRenderState();
    final current = StageRenderState();
    addTearDown(client.dispose);
    addTearDown(old.dispose);
    addTearDown(current.dispose);
    final first = StageRenderStateBinding(client: client, state: old);
    await client.started.future;
    final retired = first.dispose();
    final replacement = StageRenderStateBinding(client: client, state: current);
    addTearDown(replacement.dispose);
    client.release.complete();
    await retired;
    await Future<void>.delayed(Duration.zero);
    if (client.subscribed) {
      client.emitEvent(tokenDelta(sessionId: 's1', delta: 'Still here'));
    }
    expect(current.caption.segments.single.text, 'Still here');
    expect(old.caption.isEmpty, isTrue);
  });

  group('StageRenderStateBinding disconnect cleanup', () {
    test('a mid-turn caption, cue and frame clear on disconnect while settings survive', () async {
      final client = FakeChatClient();
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{
        'docking': 'top',
        'fontSize': 150,
        'opacity': 40,
      });
      final background = StageBackground.tintFromHex('#123456');
      final state = StageRenderState(
        actorId: 'pet-1',
        captions: style,
        background: background,
      );
      final binding = StageRenderStateBinding(client: client, state: state);
      addTearDown(state.dispose);
      addTearDown(binding.dispose);
      addTearDown(client.dispose);

      client.emitStatus(DaemonConnectionState.connected);
      // The status stream is broadcast (async delivery): establish the
      // connection before cues arrive, as on the real event lane.
      await Future<void>.delayed(Duration.zero);

      // The caption and cue arrive on the daemon event lane; the frame comes
      // from the local audio tap, as it does in the real stage.
      client.emitEvent(tokenDelta(messageId: 'm1', delta: 'Hel'));
      client.emitEvent(
        GatewayEventFrame(
          topic: EventTopic.emotionTag,
          rawTopic: EventTopic.emotionTag.wireName,
          data: <String, dynamic>{
            'tag': 'happy',
            'kind': 'emotion',
            'intensity': 0.8,
            'actor_id': 'pet-1',
            'seq': 3,
            'ts_ms': 1700000000003,
          },
        ),
      );
      expect(
        state.applyFrame(
          const LipSyncRmsData(
            actorId: 'pet-1',
            level: 0.6,
            seq: 7,
            tsMs: 1700000000007,
          ),
        ),
        isTrue,
      );

      expect(state.caption.segments.single.text, 'Hel');
      expect(state.cue?.tag, 'happy');
      expect(state.frame?.seq, 7);

      var notifications = 0;
      state.addListener(() => notifications++);
      client.emitStatus(DaemonConnectionState.disconnected);
      // The fake's status stream is broadcast (async delivery).
      await Future<void>.delayed(Duration.zero);

      expect(notifications, 1, reason: 'one notification covers the clear');
      expect(state.caption.isEmpty, isTrue);
      expect(state.cue, isNull);
      expect(state.frame, isNull);
      expect(state.captionStyle, same(style));
      expect(state.background, same(background));

      // Dedupe baselines survive the clear: a replay cannot resurrect data.
      expect(
        state.applyFrame(
          const LipSyncRmsData(actorId: 'pet-1', level: 0.9, seq: 7, tsMs: 1),
        ),
        isFalse,
      );
      expect(
        state.applyCue(
          const StageExpressionCue(
            tag: 'happy',
            kind: 'emotion',
            intensity: 0.8,
            actorId: 'pet-1',
            seq: 3,
            tsMs: 1,
          ),
        ),
        isFalse,
      );
      expect(state.cue, isNull);
      expect(state.frame, isNull);
    });
  });

  group('StageRenderStateBinding reconnect baseline reset', () {
    test('a genuine reconnect accepts fresh low-seq cues and frames from a restarted daemon', () async {
      final client = FakeChatClient();
      final state = StageRenderState(actorId: 'pet-1');
      final binding = StageRenderStateBinding(client: client, state: state);
      addTearDown(binding.dispose);
      addTearDown(state.dispose);
      addTearDown(client.dispose);

      client.emitStatus(DaemonConnectionState.connected);
      await Future<void>.delayed(Duration.zero);

      // The previous daemon instance used high sequence numbers.
      expect(
        state.applyCue(
          const StageExpressionCue(
            tag: 'happy',
            kind: 'emotion',
            intensity: 0.8,
            actorId: 'pet-1',
            seq: 100,
            tsMs: 1,
          ),
        ),
        isTrue,
      );
      expect(
        state.applyFrame(
          const LipSyncRmsData(actorId: 'pet-1', level: 0.6, seq: 100, tsMs: 1),
        ),
        isTrue,
      );

      // Socket drops, then a genuinely restarted daemon reconnects: its bus
      // seq starts over at 0, so valid cues/frames with a small seq arrive.
      client.emitStatus(DaemonConnectionState.disconnected);
      await Future<void>.delayed(Duration.zero);
      client.emitStatus(DaemonConnectionState.connected);
      await Future<void>.delayed(Duration.zero);

      expect(
        state.applyCue(
          const StageExpressionCue(
            tag: 'sad',
            kind: 'emotion',
            intensity: 0.8,
            actorId: 'pet-1',
            seq: 1,
            tsMs: 2,
          ),
        ),
        isTrue,
        reason: 'a fresh daemon restarts its sequence at 0',
      );
      expect(
        state.applyFrame(
          const LipSyncRmsData(actorId: 'pet-1', level: 0.6, seq: 1, tsMs: 2),
        ),
        isTrue,
        reason: 'a fresh daemon restarts its sequence at 0',
      );
      expect(state.cue?.tag, 'sad');
      expect(state.frame?.seq, 1);
    });
  });

  group('StageRenderStateBinding session filtering', () {
    test('a bound session drops foreign token.delta frames', () {
      final client = FakeChatClient();
      final state = StageRenderState();
      final binding = StageRenderStateBinding(
        client: client,
        state: state,
        boundSessionId: 's1',
      );
      addTearDown(binding.dispose);
      addTearDown(state.dispose);
      addTearDown(client.dispose);

      final before = state.caption;
      client.emitEvent(tokenDelta(sessionId: 's2', delta: 'foreign'));
      expect(
        state.caption,
        same(before),
        reason: 's2 must not clobber captions',
      );

      client.emitEvent(tokenDelta(sessionId: 's1', delta: 'mine'));
      expect(state.caption.segments.single.text, 'mine');
    });

    test(
      'an unbound binding learns from the stream without locking forever',
      () {
        final client = FakeChatClient();
        final state = StageRenderState();
        final binding = StageRenderStateBinding(client: client, state: state);
        addTearDown(binding.dispose);
        addTearDown(state.dispose);
        addTearDown(client.dispose);

        // Self-learn from the first delta so production works without shell
        // plumbing (mirrors chat_screen.dart:191-192).
        client.emitEvent(tokenDelta(sessionId: 's1', delta: 'hello '));
        expect(state.caption.segments.single.text, 'hello ');

        client.emitEvent(tokenDelta(sessionId: 's2', delta: 'intruder'));
        expect(
          state.caption.segments.single.text,
          'hello ',
          reason: 'a learned session must still filter foreign streams',
        );

        // A terminal frame ends the learned turn; the next turn may self-learn
        // a different session instead of being stuck on the first one seen.
        client.emitEvent(
          tokenDelta(
            sessionId: 's1',
            messageId: 'm1',
            delta: '',
            isFinal: true,
          ),
        );
        expect(state.caption.segments, isEmpty);
        client.emitEvent(tokenDelta(sessionId: 's2', delta: 'now mine'));
        expect(state.caption.segments.single.text, 'now mine');
      },
    );

    // Each reason gets a fresh client/render and its own partial turn, so a
    // regression in one arm cannot hide behind a terminal frame from the other.
    Future<void> checkNonFinalTerminal(
      WidgetTester tester,
      String reason,
    ) async {
      final client = FakeChatClient();
      final render = StageRenderState();
      addTearDown(render.dispose);
      addTearDown(client.dispose);

      // No boundSessionId: the binding self-learns s1 from the event lane.
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageScreen(client: client, render: render),
          ),
        ),
      );
      await tester.pump();

      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm1', delta: 'Partial.'),
      );
      await tester.pump();
      expect(render.caption.segments.single.text, 'Partial.');

      // The gateway marks cancelled/error frames terminal even when `final`
      // is false (chat_terminal_frame.dart): this one frame must drop the
      // partial turn on its own, with no prior terminal to clear the buffer.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm1',
          delta: '',
          isFinal: false,
          reason: reason,
        ),
      );
      await tester.pump();
      expect(render.caption.segments, isEmpty, reason: reason);

      // The same frame must release the learned session: a fresh s2 turn is
      // then accepted without needing a second terminal frame to release it.
      // A new message id also starts a clean buffer, as a real turn does.
      client.emitEvent(
        tokenDelta(sessionId: 's2', messageId: 'm2', delta: 'now mine'),
      );
      await tester.pump();
      expect(render.caption.segments.single.text, 'now mine');
    }

    testWidgets(
      'non-final cancelled terminal clears captions and releases the learned session',
      (tester) => checkNonFinalTerminal(tester, 'cancelled'),
    );

    testWidgets(
      'non-final error terminal clears captions and releases the learned session',
      (tester) => checkNonFinalTerminal(tester, 'error'),
    );

    test('setBoundSessionId retargets in place, dropping the learned session and captions', () async {
      final client = FakeChatClient();
      final actions = <String>[];
      client.onCall = (action, payload) {
        actions.add(action);
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      final state = StageRenderState();
      final binding = StageRenderStateBinding(client: client, state: state);
      addTearDown(binding.dispose);
      addTearDown(state.dispose);
      addTearDown(client.dispose);
      await Future<void>.delayed(Duration.zero); // flush the initial subscribe

      // Unbound binding learns s1 from the stream.
      client.emitEvent(tokenDelta(sessionId: 's1', delta: 'old'));
      expect(state.caption.segments.single.text, 'old');
      final listeners = client.listeners.length;
      expect(listeners, 1);

      binding.setBoundSessionId('s2');
      expect(
        state.caption.isEmpty,
        isTrue,
        reason: 'old captions clear at once',
      );
      expect(
        client.listeners.length,
        listeners,
        reason: 'the event lane stays subscribed',
      );
      expect(actions, <String>['event.subscribe']);

      client.emitEvent(tokenDelta(sessionId: 's1', delta: 'stale'));
      expect(
        state.caption.isEmpty,
        isTrue,
        reason: 'the learned session is dropped',
      );
      client.emitEvent(tokenDelta(sessionId: 's2', delta: 'new'));
      expect(state.caption.segments.single.text, 'new');

      // An unchanged id is a no-op: no clear and no event-lane churn.
      binding.setBoundSessionId('s2');
      expect(state.caption.segments.single.text, 'new');
      expect(client.listeners.length, listeners);
      expect(actions, <String>['event.subscribe']);

      // Empty normalizes to null: the explicit filter is released and the
      // binding learns the next turn from the stream again.
      binding.setBoundSessionId('');
      expect(state.caption.isEmpty, isTrue);
      client.emitEvent(tokenDelta(sessionId: 's3', delta: 'learned'));
      expect(state.caption.segments.single.text, 'learned');
      expect(client.listeners.length, listeners);
      expect(actions, <String>['event.subscribe']);
    });
  });

  group('stage captions follow the active chat session', () {
    testWidgets('switching the shell session rebinds the caption filter', (
      tester,
    ) async {
      final client = _ShellCaptionClient();
      addTearDown(client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          localizationsDelegates: AppLocalizations.localizationsDelegates,
          supportedLocales: AppLocalizations.supportedLocales,
          home: NavigationShell(
            client: client,
            sceneStorageDirectory: Directory.current,
            sceneLibraryLoader: (store) async {},
          ),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 1));

      Future<void> tapDestination(String label) async {
        await tester.tap(
          find.descendant(
            of: find.byType(NavigationBar),
            matching: find.text(label),
          ),
        );
        await tester.pumpAndSettle();
      }

      Future<void> openSession(String title) async {
        await tester.tap(find.byKey(const Key('chat-sessions-button')));
        await tester.pump();
        final tile = find.widgetWithText(ListTile, title);
        await tester.ensureVisible(tile);
        await tester.pump();
        await tester.tap(tile);
        await tester.pumpAndSettle();
      }

      List<String> captionTexts() => tester
          .widget<StageCaptionOverlay>(find.byType(StageCaptionOverlay))
          .caption
          .segments
          .map((segment) => segment.text)
          .toList();

      // The stage is mounted before a session is chosen: only a later shell
      // rebuild can hand it the chat session id.
      await tapDestination('Chat');
      await openSession('First session'); // s1

      await tapDestination('Stage');
      expect(
        tester.widget<StageScreen>(find.byType(StageScreen)).boundSessionId,
        's1',
      );
      final subscribesBefore = client.eventRpcCount('event.subscribe');
      final unsubscribesBefore = client.eventRpcCount('event.unsubscribe');

      client.emitEvent(
        tokenDelta(sessionId: 's2', messageId: 'foreign', delta: 'S2 FOREIGN'),
      );
      await tester.pump();
      expect(captionTexts(), isEmpty, reason: 's2 must not caption an s1 chat');

      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'mine', delta: 'S1 MINE'),
      );
      await tester.pump();
      expect(captionTexts(), <String>['S1 MINE']);

      // Switch the shell's active session. StageScreen must rebuild its
      // binding: s1 is now foreign and s2 is the only stream it accepts.
      await tapDestination('Chat');
      await openSession('Second session'); // s2
      await tapDestination('Stage');
      expect(
        tester.widget<StageScreen>(find.byType(StageScreen)).boundSessionId,
        's2',
      );

      // A session-only change retargets the filter in place: no event-lane
      // churn, so no unsubscribe can land after a replacement subscribe.
      expect(
        client.eventRpcCount('event.unsubscribe'),
        unsubscribesBefore,
        reason: 'session switching must not unsubscribe the daemon topic',
      );
      expect(
        client.eventRpcCount('event.subscribe'),
        subscribesBefore,
        reason: 'session switching must not recreate the event binding',
      );
      expect(
        captionTexts(),
        isEmpty,
        reason: "the previous session's captions clear immediately",
      );

      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'stale', delta: 'S1 STALE'),
      );
      await tester.pump();
      expect(captionTexts(), isNot(contains('S1 STALE')));

      client.emitEvent(
        tokenDelta(sessionId: 's2', messageId: 'new', delta: 'S2 NEW'),
      );
      await tester.pump();
      expect(captionTexts(), <String>['S2 NEW']);
    });
  });

  group('stage event-lane replacement ordering', () {
    testWidgets(
      'a render replacement keeps one token.delta subscription when unsubscribe is delayed',
      (tester) async {
        final client = _ShellCaptionClient(delayEventUnsubscribe: true);
        addTearDown(client.dispose);
        final first = StageRenderState();
        final second = StageRenderState();
        addTearDown(first.dispose);
        addTearDown(second.dispose);

        Future<void> pumpStage(StageRenderState render) => tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: StageScreen(client: client, render: render),
            ),
          ),
        );

        await pumpStage(first);
        expect(client.eventRpcCount('event.subscribe'), 1);
        expect(client.eventRpcCount('event.unsubscribe'), 0);
        expect(client.activeTokenDeltaSubscriptions, 1);

        // The replacement must wait for the old unsubscribe to complete on
        // this client before it subscribes to the shared topic.
        await pumpStage(second);
        await tester.pump();

        expect(client.eventRpcCount('event.subscribe'), 1);
        expect(client.eventRpcCount('event.unsubscribe'), 1);

        client.completeEventUnsubscribe();
        await tester.pump();
        expect(client.eventRpcCount('event.subscribe'), 2);
        expect(client.activeTokenDeltaSubscriptions, 1);
        client.emitEvent(tokenDelta(sessionId: 's1', delta: 'Still live'));
        await tester.pump();
        expect(second.caption.segments.single.text, 'Still live');
        expect(first.caption.isEmpty, isTrue);
      },
    );
  });
}

class _ShellCaptionClient extends FakeChatClient {
  _ShellCaptionClient({this.delayEventUnsubscribe = false});

  /// Event-lane RPCs this fake has seen, with their topic lists. The stage
  /// binding carries `token.delta`; chat only ever carries `emotion.tag`.
  final List<String> eventActions = <String>[];
  final List<List<String>> eventTopics = <List<String>>[];

  /// Hold `event.unsubscribe` open while the replacement binding is created.
  final bool delayEventUnsubscribe;
  final Completer<void> _unsubscribeGate = Completer<void>();

  void completeEventUnsubscribe() {
    if (!_unsubscribeGate.isCompleted) _unsubscribeGate.complete();
  }

  int eventRpcCount(String action) {
    var count = 0;
    for (var i = 0; i < eventActions.length; i++) {
      if (eventActions[i] == action && eventTopics[i].contains('token.delta')) {
        count++;
      }
    }
    return count;
  }

  /// Net active `token.delta` subscriptions from the daemon's point of view:
  /// each subscribe activates the topic, each unsubscribe deactivates it, so
  /// the final value depends on the order the RPCs landed.
  int get activeTokenDeltaSubscriptions {
    var active = 0;
    for (var i = 0; i < eventActions.length; i++) {
      if (!eventTopics[i].contains('token.delta')) continue;
      active = eventActions[i] == 'event.subscribe' ? 1 : 0;
    }
    return active;
  }

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (section == 'captions') {
      return <String, dynamic>{'enabled': true, 'docking': 'bottom'};
    }
    return const <String, dynamic>{};
  }

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (action == 'event.subscribe' || action == 'event.unsubscribe') {
      eventActions.add(action);
      eventTopics.add(
        (payload?['topics'] as List<dynamic>? ?? const <dynamic>[])
            .map((topic) => topic.toString())
            .toList(),
      );
      if (action == 'event.unsubscribe' && delayEventUnsubscribe) {
        await _unsubscribeGate.future;
      }
    }
    switch (action) {
      case 'cards.list':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'cards': <dynamic>[], 'truncated': false},
        );
      case 'sessions.list':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'sessions': <Map<String, dynamic>>[
              <String, dynamic>{'id': 's1', 'title': 'First session'},
              <String, dynamic>{'id': 's2', 'title': 'Second session'},
            ],
          },
        );
      case 'chat.history':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'messages': <dynamic>[], 'truncated': false},
        );
      default:
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    }
  }
}
