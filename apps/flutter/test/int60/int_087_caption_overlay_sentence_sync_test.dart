// SPDX-License-Identifier: MIT

// Deterministic caption overlay / head-tethered plank / caption controller
// integration tests. Pure widget renders plus the sentence-sync accumulator;
// no daemon, socket, or platform channel involved. Every frame is driven
// directly, so results are stable across runs.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/stage/head_tethered_caption.dart';
import 'package:anima_control/legacy/captions/stage_caption_overlay.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';

StageCaptionSnapshot _snap({
  required List<CaptionSegment> segments,
  String speaker = '',
}) =>
    StageCaptionSnapshot(speakerText: speaker, segments: segments);

CaptionSegment _seg(String text, {bool active = false, String color = ''}) =>
    CaptionSegment(text: text, color: color, isActive: active);

StageCaptionStyle _plankStyle({
  bool enabled = true,
  bool headEnabled = true,
  StageCaptionDocking docking = StageCaptionDocking.bottom,
  double opacity = 50,
  double fontSize = 100,
}) =>
    StageCaptionStyle(
      enabled: enabled,
      headEnabled: headEnabled,
      docking: docking,
      opacity: opacity,
      fontSize: fontSize,
    );

Widget _plankWidget({
  required StageCaptionSnapshot caption,
  StageCaptionStyle? style,
  ModelHeadAnchor? anchor,
  double width = 800,
  double height = 600,
}) {
  return MaterialApp(
    home: Scaffold(
      body: SizedBox(
        width: width,
        height: height,
        child: HeadTetheredCaption(
          caption: caption,
          style: style ?? _plankStyle(),
          anchor: anchor,
        ),
      ),
    ),
  );
}

Finder _plankText(WidgetTester tester) => find.descendant(
  of: find.byType(HeadTetheredCaption),
  matching: find.byType(Text),
);

Future<void> _unmount(WidgetTester tester) async {
  await tester.pumpWidget(const MaterialApp(home: SizedBox.shrink()));
  await tester.pump();
}

void main() {
  group('StageCaptionOverlay widget', () {
    testWidgets('renders speaker nameplate, segments and active accent', (
      tester,
    ) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageCaptionOverlay(
              caption: _snap(
                segments: <CaptionSegment>[
                  _seg('first'),
                  _seg('second', active: true, color: '#FF0000'),
                ],
                speaker: 'Neko',
              ),
            ),
          ),
        ),
      );

      expect(find.text('Neko'), findsOneWidget);
      expect(find.text('first'), findsOneWidget);
      expect(find.text('second'), findsOneWidget);

      final active = tester.widget<Text>(find.text('second'));
      expect(active.style?.fontWeight, FontWeight.w700);
      expect(active.style?.color, const Color(0xFFFF0000));

      final first = tester.widget<Text>(find.text('first'));
      expect(first.style?.fontWeight, FontWeight.w500);
    });

    testWidgets('hides when disabled, docked none, or empty', (
      tester,
    ) async {
      // Disabled.
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageCaptionOverlay(
              caption: _snap(segments: <CaptionSegment>[_seg('x')]),
              style: const StageCaptionStyle(enabled: false),
            ),
          ),
        ),
      );
      expect(find.byType(StageCaptionOverlay), findsOneWidget);
      expect(find.text('x'), findsNothing);

      // Docking none.
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageCaptionOverlay(
              caption: _snap(segments: <CaptionSegment>[_seg('x')]),
              style: const StageCaptionStyle(docking: StageCaptionDocking.none),
            ),
          ),
        ),
      );
      expect(find.text('x'), findsNothing);

      // Empty snapshot.
      await tester.pumpWidget(
        const MaterialApp(
          home: Scaffold(
            body: StageCaptionOverlay(caption: StageCaptionSnapshot()),
          ),
        ),
      );
      expect(find.byType(Text), findsNothing);
    });

    testWidgets('docking top and font scale flow into Align/Transform', (
      tester,
    ) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageCaptionOverlay(
              caption: _snap(segments: <CaptionSegment>[_seg('hello')]),
              style: const StageCaptionStyle(
                docking: StageCaptionDocking.top,
                fontSize: 150,
              ),
            ),
          ),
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
      expect(transform.transform.getMaxScaleOnAxis(), closeTo(1.5, 1e-9));
    });
  });

  group('StageCaptionController sentence-sync', () {
    test('terminal marker splits into sentences with the first active', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'Hello world. Good night.',
        'seq': 1,
        'final': true,
      });

      final segments = controller.snapshot.segments;
      expect(segments, hasLength(2));
      expect(segments[0].text, 'Hello world.');
      expect(segments[0].isActive, isTrue);
      expect(segments[1].text, 'Good night.');
      expect(segments[1].isActive, isFalse);
    });

    test('a new message_id replaces the buffer', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'First turn',
        'seq': 1,
      });
      expect(controller.snapshot.segments.single.text, 'First turn');

      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm2',
        'delta': 'Second turn',
        'seq': 2,
      });
      expect(controller.snapshot.segments.single.text, 'Second turn');
    });

    test('a non-complete terminal frame drops the partial turn', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'Partial thought',
        'seq': 1,
      });
      expect(controller.snapshot.segments.single.text, 'Partial thought');

      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': '',
        'seq': 2,
        'final': false,
        'reason': 'cancelled',
      });
      expect(controller.snapshot.segments, isEmpty);
    });

    test('advanceCaptionPlayback moves the active sentence', () {
      final controller = StageCaptionController();
      controller.applyTokenDelta(<String, dynamic>{
        'message_id': 'm1',
        'delta': 'Hello world. Goodbye.',
        'seq': 1,
        'final': true,
      });
      expect(controller.snapshot.segments[0].isActive, isTrue);

      // First frame anchors the clock; one window later sentence 0 is still
      // active (65 ms < 130 ms weight of "Hello world.").
      controller.advanceCaptionPlayback(const LipSyncRmsData(
        actorId: 'character-7',
        level: 0.5,
        seq: 1,
        tsMs: 1000,
      ));
      expect(controller.snapshot.segments[0].isActive, isTrue);

      // Past the weight of sentence 0 but within sentence 1 => sentence 1.
      controller.advanceCaptionPlayback(const LipSyncRmsData(
        actorId: 'character-7',
        level: 0.5,
        seq: 2,
        tsMs: 1100,
      ));
      expect(controller.snapshot.segments[1].isActive, isTrue);
    });
  });

  group('StageCaptionStyle settings parsing', () {
    test('fromSettings parses docking, font, opacity and head fields', () {
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{
        'enabled': true,
        'docking': 'top',
        'fontSize': 150,
        'opacity': 70,
        'headTetheredCaptionEnabled': true,
        'headTetheredCaptionOffset': <String, dynamic>{'x': 5, 'y': -8},
        'headTetheredCaptionFollowStrength': 40,
      });

      expect(style.enabled, isTrue);
      expect(style.docking, StageCaptionDocking.top);
      expect(style.fontSize, 150);
      expect(style.opacity, 70);
      expect(style.scale, closeTo(1.5, 1e-9));
      expect(style.alpha, closeTo(0.7, 1e-9));
      expect(style.headEnabled, isTrue);
      expect(style.headOffsetX, 5);
      expect(style.headOffsetY, -8);
      expect(style.headFollowStrength, 40);
    });

    test('missing settings fall back to bottom docking and defaults', () {
      final style = StageCaptionStyle.fromSettings(<String, dynamic>{});
      expect(style.enabled, isTrue);
      expect(style.docking, StageCaptionDocking.bottom);
      expect(style.fontSize, 100);
      expect(style.opacity, 20);
      expect(style.headEnabled, isFalse);

      final nullStyle = StageCaptionStyle.fromSettings(null);
      expect(nullStyle.docking, StageCaptionDocking.bottom);
      expect(nullStyle.showsHeadPlank, isFalse);
    });

    test('dockingFrom maps known edges and falls back to bottom', () {
      expect(
        StageCaptionStyle.dockingFrom('top'),
        StageCaptionDocking.top,
      );
      expect(
        StageCaptionStyle.dockingFrom('head'),
        StageCaptionDocking.head,
      );
      expect(
        StageCaptionStyle.dockingFrom('none'),
        StageCaptionDocking.none,
      );
      expect(
        StageCaptionStyle.dockingFrom('bogus'),
        StageCaptionDocking.bottom,
      );
      expect(StageCaptionStyle.dockingFrom(null), StageCaptionDocking.bottom);
    });
  });

  group('HeadTetheredCaption plank', () {
    testWidgets('shows with headEnabled, hides when disabled or no text', (
      tester,
    ) async {
      // headEnabled shows the plank.
      await tester.pumpWidget(
        _plankWidget(
          caption: _snap(segments: <CaptionSegment>[_seg('Hello there')]),
        ),
      );
      await tester.pump();
      expect(find.text('Hello there'), findsOneWidget);

      // head docking alone also shows the plank.
      await tester.pumpWidget(
        _plankWidget(
          caption: _snap(segments: <CaptionSegment>[_seg('Docked head')]),
          style: _plankStyle(
            headEnabled: false,
            docking: StageCaptionDocking.head,
          ),
        ),
      );
      await tester.pump();
      expect(find.text('Docked head'), findsOneWidget);

      // Disabled hides even with text.
      await tester.pumpWidget(
        _plankWidget(
          caption: _snap(segments: <CaptionSegment>[_seg('Hidden')]),
          style: _plankStyle(enabled: false),
        ),
      );
      await tester.pump();
      expect(find.text('Hidden'), findsNothing);

      // Empty snapshot hides.
      await tester.pumpWidget(
        _plankWidget(caption: const StageCaptionSnapshot()),
      );
      await tester.pump();
      expect(_plankText(tester), findsNothing);
    });

    testWidgets('clamps plank to the left viewport edge', (tester) async {
      await tester.pumpWidget(
        _plankWidget(
          caption: _snap(segments: <CaptionSegment>[_seg('Left edge')]),
          anchor: const ModelHeadAnchor(position: Offset(10, 50)),
        ),
      );
      await tester.pump();
      // minX = halfWidth(150) + margin(12) = 162; clamp(10, 162, 638) = 162;
      // left = 162 - 150 = 12. Default headOffsetY (-15) => top = 35.
      final positioned = tester.widget<Positioned>(
        find.descendant(
          of: find.byType(HeadTetheredCaption),
          matching: find.byType(Positioned),
        ),
      );
      expect(positioned.left, 12);
      expect(positioned.top, 35);
    });

    testWidgets('cancels the pacing timer on dispose without throwing', (
      tester,
    ) async {
      const long =
          'Alpha bravo charlie delta. Echo foxtrot golf hotel india juliet kilo lima mike november.';
      await tester.pumpWidget(
        _plankWidget(
          caption: _snap(segments: <CaptionSegment>[_seg(long)]),
        ),
      );
      await tester.pump();
      expect(find.byType(HeadTetheredCaption), findsOneWidget);
      await _unmount(tester);
      // Advancing fake time after dispose must not throw or resurrect text.
      await tester.pump(const Duration(seconds: 30));
      expect(find.byType(HeadTetheredCaption), findsNothing);
    });
  });

  group('caption transform and sub-chunking', () {
    test('captionPlankTransform applies yaw squash and roll angle', () {
      final t = captionPlankTransform(
        const ModelHeadAnchor(
          position: Offset(10, 20),
          yaw: 1,
          pitch: 1,
          roll: 1,
        ),
        const StageCaptionStyle(
          headFollowStrength: 100,
          headOffsetX: 0,
          headOffsetY: 0,
        ),
      );
      expect(t.position, const Offset(10, 20));
      expect(t.scaleX, closeTo(0.82, 1e-9));
      expect(t.scaleY, closeTo(1.04, 1e-9));
      expect(t.skewX, closeTo(0.10, 1e-9));
      expect(t.skewY, closeTo(-0.04, 1e-9));
      expect(t.angle, closeTo(0.35, 1e-9));
    });

    test('zero strength collapses to anchor plus offset, flat', () {
      final t = captionPlankTransform(
        const ModelHeadAnchor(position: Offset(3, 4), yaw: 1, roll: 1),
        const StageCaptionStyle(
          headFollowStrength: 0,
          headOffsetX: 7,
          headOffsetY: 8,
        ),
      );
      expect(t.position, const Offset(10, 12));
      expect((t.scaleX, t.scaleY, t.skewX, t.skewY, t.angle),
          (1.0, 1.0, 0.0, 0.0, 0.0));
    });

    test('subChunkCaptionText packs clauses and hard-slices long words', () {
      expect(subChunkCaptionText(''), isEmpty);
      expect(subChunkCaptionText('  hello world  '), <String>['hello world']);
      expect(
        subChunkCaptionText('abcdefgh', maxChars: 3),
        <String>['abc', 'def', 'gh'],
      );
      const longText =
          'Alpha bravo charlie delta. Echo foxtrot golf hotel india juliet kilo lima mike november oscar.';
      final clauses = subChunkCaptionText(longText);
      expect(clauses, <String>[
        'Alpha bravo charlie delta.',
        'Echo foxtrot golf hotel india juliet kilo lima mike november oscar.'
      ]);
      for (final c in clauses) {
        expect(c.length, lessThanOrEqualTo(80));
      }
      expect(clauses.join(' '), longText);
    });
  });
}
