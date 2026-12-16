// SPDX-License-Identifier: MIT

// W241: StageScreen didUpdateWidget / strip / sticker / error branches.
// Public widget only; external StageRenderState is inspected after pumps.

import 'dart:async';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/features/stage/stage_control_strip_state.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../support/fakes.dart';

class RecordingClient extends FakeChatClient {
  final List<Map<String, dynamic>> settingsWrites = [];
  final List<String> dispatchActions = [];
  bool throwOnSettingsSet = false;
  bool throwOnDispatch = false;
  String? dispatchErrorFor;

  @override
  Future<bool> settingsSet(String section, Map<String, dynamic> settings) async {
    settingsWrites.add({'section': section, ...settings});
    if (throwOnSettingsSet) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.notConnected,
        message: 'boom settings',
      );
    }
    return true;
  }

  @override
  Future<bool> controlStripDispatch(String action, {bool? visible}) async {
    dispatchActions.add(action);
    if (throwOnDispatch || dispatchErrorFor == action) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.notConnected,
        message: 'boom dispatch',
      );
    }
    return true;
  }
}

const _pngB64 =
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw8AAwMCAO+ip1sAAAAASUVORK5CYII=';

void main() {
  group('W241 StageScreen', () {
    late RecordingClient client;
    late StageRenderState render;
    late StreamController<LipSyncRmsData> frames;

    setUp(() {
      client = RecordingClient();
      render = StageRenderState();
      frames = StreamController<LipSyncRmsData>.broadcast();
      client.onCall = (action, payload) {
        if (action == 'stickers.list') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'stickers': <Map<String, dynamic>>[
                <String, dynamic>{
                  'id': 'cat',
                  'name': 'Cat',
                  'size': 70,
                  'createdAt': 1700000000000,
                  'updatedAt': 1700000000000,
                },
              ],
            },
          );
        }
        if (action == 'stickers.get') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'id': payload?['id'],
              'name': 'Cat',
              'dataB64': _pngB64,
            },
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
    });

    tearDown(() async {
      await frames.close();
      render.dispose();
      client.dispose();
    });

    Widget stage({
      StageControlStripState? stripState,
      ModelStageStatus resourceStatus = ModelStageStatus.none,
      String? actorId,
      bool? paused,
      StageBackground? background,
      StageCaptionStyle? captionStyle,
      StageRenderState? r,
      Stream<LipSyncRmsData>? f,
    }) {
      return MaterialApp(
        home: Scaffold(
          body: StageScreen(
            client: client,
            render: r ?? render,
            stripState: stripState,
            resourceStatus: resourceStatus,
            actorId: actorId,
            paused: paused,
            background: background,
            captionStyle: captionStyle,
            frames: f,
          ),
        ),
      );
    }

    testWidgets('didUpdate: paused, actorId, background, captionStyle propagate', (tester) async {
      await tester.pumpWidget(stage(actorId: 'a1', paused: false));
      await tester.pump();
      expect(render.actorId, 'a1');
      expect(render.paused, isFalse);

      const tint = StageBackground(kind: StageBackgroundKind.tint, tint: 0xFF112233);
      const style = StageCaptionStyle(
        enabled: false,
        docking: StageCaptionDocking.top,
        fontSize: 150,
      );
      await tester.pumpWidget(stage(
        actorId: 'a2',
        paused: true,
        background: tint,
        captionStyle: style,
      ));
      await tester.pump();
      // Post-frame init sync + didUpdate both land on the shared render.
      expect(render.actorId, 'a2');
      expect(render.paused, isTrue);
      expect(render.background.kind, StageBackgroundKind.tint);
      expect(render.background.tint, 0xFF112233);
      expect(render.captionStyle.docking, StageCaptionDocking.top);
      expect(render.captionStyle.fontSize, 150);
      expect(render.captionStyle.enabled, isFalse);

      // Clearing background/captionStyle falls back to defaults.
      await tester.pumpWidget(stage(actorId: 'a2', paused: true));
      await tester.pump();
      expect(render.background.kind, StageBackgroundKind.none);
      expect(render.captionStyle, isA<StageCaptionStyle>());
      expect(render.captionStyle.docking, StageCaptionDocking.bottom);
      expect(render.captionStyle.enabled, isTrue);
    });

    testWidgets('didUpdate: resourceStatus none->loading shows pill immediately', (tester) async {
      await tester.pumpWidget(stage(resourceStatus: ModelStageStatus.none));
      await tester.pump();
      expect(find.byKey(const Key('resource-status-pill')), findsNothing);

      await tester.pumpWidget(stage(resourceStatus: ModelStageStatus.loading));
      await tester.pump();
      expect(find.text('Resources loading...'), findsOneWidget);

      await tester.pumpWidget(stage(resourceStatus: ModelStageStatus.none));
      await tester.pump();
      // Delayed transition: pill still present until timer fires.
      expect(find.byKey(const Key('resource-status-pill')), findsOneWidget);
    });

    testWidgets('didUpdate: frames stream swap re-subscribes to new stream', (tester) async {
      final other = StreamController<LipSyncRmsData>.broadcast();
      addTearDown(other.close);
      await tester.pumpWidget(stage(actorId: 'a1', f: frames.stream));
      await tester.pump();
      frames.add(const LipSyncRmsData(actorId: 'a1', level: 0.5, seq: 1, tsMs: 1));
      await tester.pump();
      expect(render.frame?.seq, 1);

      await tester.pumpWidget(stage(actorId: 'a1', f: other.stream));
      await tester.pump();
      other.add(const LipSyncRmsData(actorId: 'a1', level: 0.9, seq: 2, tsMs: 2));
      await tester.pump();
      expect(render.frame?.seq, 2);
      expect(render.frame?.level, 0.9);

      // Old stream no longer drives frames after swap.
      frames.add(const LipSyncRmsData(actorId: 'a1', level: 0.1, seq: 3, tsMs: 3));
      await tester.pump();
      expect(render.frame?.seq, 2);
    });

    testWidgets('didUpdate: wrong-actor frame dropped after actorId change', (tester) async {
      await tester.pumpWidget(stage(actorId: 'a1', f: frames.stream));
      await tester.pump();
      await tester.pumpWidget(stage(actorId: 'a2', f: frames.stream));
      await tester.pump();
      frames.add(const LipSyncRmsData(actorId: 'a1', level: 0.5, seq: 1, tsMs: 1));
      await tester.pump();
      expect(render.frame, isNull);
      frames.add(const LipSyncRmsData(actorId: 'a2', level: 0.7, seq: 1, tsMs: 2));
      await tester.pump();
      expect(render.frame?.level, 0.7);
    });

    testWidgets('didUpdate: stripState swap replaces collapsed strip', (tester) async {
      final collapsed = StageControlStripState(collapsed: true);
      await tester.pumpWidget(stage(stripState: collapsed));
      await tester.pump();
      expect(find.byTooltip('stage'), findsNothing);
      expect(find.byIcon(Icons.expand_more), findsOneWidget);

      final open = StageControlStripState(collapsed: false);
      await tester.pumpWidget(stage(stripState: open));
      await tester.pump();
      expect(find.byTooltip('stage'), findsOneWidget);
      expect(find.byIcon(Icons.expand_more), findsNothing);
    });

    testWidgets("'__expand' strip action uncollapses the strip", (tester) async {
      final strip = StageControlStripState(collapsed: true);
      await tester.pumpWidget(stage(stripState: strip));
      await tester.pump();
      await tester.tap(find.byIcon(Icons.expand_more));
      await tester.pump();
      expect(strip.collapsed, isFalse);
      expect(find.byTooltip('stage'), findsOneWidget);
    });

    testWidgets('didUpdate: render swap applies paused/background/caption to new render', (tester) async {
      final oldRender = StageRenderState();
      await tester.pumpWidget(stage(r: oldRender));
      await tester.pump();

      final newRender = StageRenderState();
      addTearDown(newRender.dispose);
      const tint = StageBackground(kind: StageBackgroundKind.tint, tint: 0xFF445566);
      const style = StageCaptionStyle(docking: StageCaptionDocking.head, fontSize: 120);
      await tester.pumpWidget(stage(
        r: newRender,
        paused: true,
        background: tint,
        captionStyle: style,
      ));
      await tester.pump();
      expect(newRender.paused, isTrue);
      expect(newRender.background.tint, 0xFF445566);
      expect(newRender.captionStyle.docking, StageCaptionDocking.head);
      expect(newRender.captionStyle.fontSize, 120);
      // Old external render is detached (still owned by caller, undisposed by screen).
      oldRender.dispose();
    });

    testWidgets("caption strip tap (hidden) shows bottom + enabled via settings.set", (tester) async {
      render.setCaptionStyle(const StageCaptionStyle(
        enabled: false,
        docking: StageCaptionDocking.none,
      ));
      await tester.pumpWidget(stage());
      await tester.pump();
      await tester.tap(find.byTooltip('caption'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 10));
      expect(render.captionStyle.docking, StageCaptionDocking.bottom);
      expect(render.captionStyle.enabled, isTrue);
      expect(client.settingsWrites, hasLength(1));
      expect(client.settingsWrites.single['section'], 'captions');
      expect(client.settingsWrites.single['docking'], 'bottom');
      expect(client.settingsWrites.single['enabled'], isTrue);
    });

    testWidgets('caption strip error rolls back local docking', (tester) async {
      client.throwOnSettingsSet = true;
      await tester.pumpWidget(stage()); // default: visible bottom
      await tester.pump();
      expect(render.captionStyle.isVisible, isTrue);
      await tester.tap(find.byTooltip('caption'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 10));
      // Rolled back to bottom/visible.
      expect(render.captionStyle.docking, StageCaptionDocking.bottom);
      expect(render.captionStyle.isVisible, isTrue);
      expect(client.settingsWrites.single['docking'], 'none');
    });

    testWidgets("'stage' strip dispatch error rolls back openPanel", (tester) async {
      client.throwOnDispatch = true;
      final strip = StageControlStripState();
      await tester.pumpWidget(stage(stripState: strip));
      await tester.pump();
      await tester.tap(find.byTooltip('stage'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 10));
      expect(client.dispatchActions, ['stage']);
      expect(strip.openPanel, isNull);
    });

    testWidgets('sticker spawn and drag-move via overlay', (tester) async {
      await tester.pumpWidget(stage());
      await tester.pump();
      await tester.tap(find.byKey(const Key('sticker-spawn-button')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      await tester.tap(find.byKey(const ValueKey<String>('sticker-spawn-cat')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      await tester.tap(find.byKey(const Key('sticker-duration-none')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      final placementFinder =
          find.byKey(const ValueKey<String>('sticker-placement-sticker-1'));
      expect(placementFinder, findsOneWidget);
      // Positioned left/top are exact; getTopLeft is polluted by the sticker
      // rotation transform, so assert the placement coordinates instead.
      Positioned pos() => tester.widget<Positioned>(placementFinder);
      final beforeLeft = pos().left!;
      final beforeTop = pos().top!;

      // startGesture+moveBy mirrors sticker_overlay_test.dart: tester.drag
      // only delivers the slop fraction through onPanUpdate here.
      final drag = await tester.startGesture(tester.getCenter(placementFinder));
      await drag.moveBy(const Offset(24, 12));
      await tester.pump();
      // moveBy delivers a coalesced fraction of the offset through
      // onPanUpdate (touch slop + event coalescing); assert the move
      // direction and magnitude loosely instead of exact pixels.
      expect(pos().left! - beforeLeft, greaterThan(0));
      expect(pos().left! - beforeLeft, lessThanOrEqualTo(24.0001));
      expect(pos().top! - beforeTop, greaterThan(0));
      expect(pos().top! - beforeTop, lessThanOrEqualTo(12.0001));
      await drag.up();
      await tester.pump();
    });

    testWidgets('sticker hover reveals delete and dispatch removes overlay',
        (tester) async {
      // Give the stage a wide surface so StickerPlacementStore's 10–90%
      // scatter always lands clear of the corner overlays and viewport edges.
      tester.view.devicePixelRatio = 1.0;
      tester.view.physicalSize = const Size(2000, 1600);
      addTearDown(tester.view.reset);

      await tester.pumpWidget(stage());
      await tester.pump();
      await tester.tap(find.byKey(const Key('sticker-spawn-button')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      await tester.tap(find.byKey(const ValueKey<String>('sticker-spawn-cat')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      await tester.tap(find.byKey(const Key('sticker-duration-none')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      final placementFinder =
          find.byKey(const ValueKey<String>('sticker-placement-sticker-1'));
      expect(placementFinder, findsOneWidget);
      // Hover reveals the delete button (covers the _hovered branch); the
      // physical press itself is covered deterministically at the overlay
      // level in w254 (same-pointer press), because pressing the tiny
      // rotated button here is timing-sensitive (spawn jitter rotation +
      // the +4° hover wiggle shift the 20px target between the coordinate
      // read and the down event). Dispatching the rendered button's own
      // onPressed exercises StageScreen._removeSticker through the real
      // StickerOverlay.onRemoved wiring.
      final gesture = await tester.createGesture(kind: PointerDeviceKind.mouse);
      addTearDown(gesture.removePointer);
      await gesture.addPointer(location: Offset.zero);
      await gesture.moveTo(tester.getCenter(placementFinder));
      await tester.pump();
      await tester.pump();
      final deleteFinder = find.byKey(const Key('sticker-delete-placement'));
      expect(deleteFinder, findsOneWidget);
      final button = tester.widget<IconButton>(deleteFinder);
      expect(button.onPressed, isNotNull);
      button.onPressed!();
      await tester.pump();
      expect(placementFinder, findsNothing);
    });
  });
}
