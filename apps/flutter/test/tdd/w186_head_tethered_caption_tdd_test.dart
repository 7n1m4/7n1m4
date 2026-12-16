// SPDX-License-Identifier: MIT

// W186 TDD sweep for HeadTetheredCaption: hidden/shown gates, active-segment
// selection, accent parsing, anchor clamping, plank transform math,
// sub-chunking, and the reading-pace timer (fake-async pumps only).

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/head_tethered_caption.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';

StageCaptionStyle _shownStyle({
  bool enabled = true,
  bool headEnabled = true,
  StageCaptionDocking docking = StageCaptionDocking.bottom,
  double opacity = 50,
  double fontSize = 100,
  double headOffsetX = 0,
  double headOffsetY = 0,
  double headFollowStrength = 100,
}) => StageCaptionStyle(
  enabled: enabled,
  headEnabled: headEnabled,
  docking: docking,
  opacity: opacity,
  fontSize: fontSize,
  headOffsetX: headOffsetX,
  headOffsetY: headOffsetY,
  headFollowStrength: headFollowStrength,
);

StageCaptionSnapshot _snap(
  String text, {
  String? speaker,
  String color = '',
  bool active = true,
}) => StageCaptionSnapshot(
  speakerText: speaker ?? '',
  segments: <CaptionSegment>[
    CaptionSegment(text: text, color: color, isActive: active),
  ],
);

Widget _wrap({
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
          style: style ?? _shownStyle(),
          anchor: anchor,
        ),
      ),
    ),
  );
}

/// Prod pacing delay for a shown chunk: ~16 chars/sec, min 1500ms
/// (mirrors `_HeadTetheredCaptionState._scheduleNext`).
int _paceDelayMs(String chunk) {
  final ms = chunk.length * 1000 ~/ 16;
  return ms < 1500 ? 1500 : ms;
}

Finder _barContainer() => find.descendant(
  of: find.byType(HeadTetheredCaption),
  matching: find.byType(Container),
);

Finder _plankText() => find.descendant(
  of: find.byType(HeadTetheredCaption),
  matching: find.byType(Text),
);

Future<void> _unmount(WidgetTester tester) async {
  await tester.pumpWidget(const MaterialApp(home: SizedBox.shrink()));
  await tester.pump();
}

void main() {
  group('captionPlankTransform', () {
    const flat = StageCaptionStyle(headFollowStrength: 0);

    test('strength zero collapses to anchor plus offset, flat', () {
      final t = captionPlankTransform(
        const ModelHeadAnchor(position: Offset(10, 20), yaw: 1, pitch: 1, roll: 1),
        flat,
      );
      expect(t.position, const Offset(10, 5)); // default offset (0, -15)
      expect(t.scaleX, 1);
      expect(t.scaleY, 1);
      expect(t.skewX, 0);
      expect(t.skewY, 0);
      expect(t.angle, 0);
    });

    test('negative strength clamps to zero', () {
      final t = captionPlankTransform(
        const ModelHeadAnchor(position: Offset(0, 0), yaw: 0.5, roll: 0.5),
        const StageCaptionStyle(headFollowStrength: -40),
      );
      expect(t.scaleX, 1);
      expect(t.angle, 0);
    });

    test('strength above 100 clamps to full', () {
      final t = captionPlankTransform(
        const ModelHeadAnchor(position: Offset(0, 0), yaw: 1),
        const StageCaptionStyle(headFollowStrength: 250),
      );
      expect(t.scaleX, closeTo(1 - 0.18, 1e-9));
    });

    test('half strength halves pose effects', () {
      final t = captionPlankTransform(
        const ModelHeadAnchor(position: Offset(0, 0), yaw: 1, pitch: 1, roll: 1),
        const StageCaptionStyle(headFollowStrength: 50),
      );
      expect(t.scaleX, closeTo(1 - 0.09, 1e-9));
      expect(t.scaleY, closeTo(1 + 0.02, 1e-9));
      expect(t.skewX, closeTo(0.05, 1e-9));
      expect(t.skewY, closeTo(-0.02, 1e-9));
      expect(t.angle, closeTo(0.175, 1e-9));
    });

    test('negative pose flips skew and angle', () {
      final t = captionPlankTransform(
        const ModelHeadAnchor(position: Offset(3, 4), yaw: -1, pitch: -1, roll: -1),
        const StageCaptionStyle(
          headFollowStrength: 100,
          headOffsetX: 7,
          headOffsetY: 8,
        ),
      );
      expect(t.position, const Offset(10, 12));
      expect(t.skewX, closeTo(-0.10, 1e-9));
      expect(t.skewY, closeTo(0.04, 1e-9));
      expect(t.angle, closeTo(-0.35, 1e-9));
      // Squash/grow use magnitudes, so they stay on the same side.
      expect(t.scaleX, closeTo(0.82, 1e-9));
      expect(t.scaleY, closeTo(1.04, 1e-9));
    });

    test('out-of-range pose values clamp to unit', () {
      final t = captionPlankTransform(
        const ModelHeadAnchor(position: Offset(0, 0), yaw: 9, pitch: -9, roll: 2),
        const StageCaptionStyle(headFollowStrength: 100),
      );
      expect(t.skewX, closeTo(0.10, 1e-9));
      expect(t.skewY, closeTo(0.04, 1e-9));
      expect(t.angle, closeTo(0.35, 1e-9));
    });

    test('non-finite pose values fall back to flat', () {
      final t = captionPlankTransform(
        const ModelHeadAnchor(
          position: Offset.zero,
          yaw: double.infinity,
          pitch: double.nan,
          roll: double.negativeInfinity,
        ),
        const StageCaptionStyle(headFollowStrength: 100),
      );
      expect(t.scaleX, 1);
      expect(t.scaleY, 1);
      expect(t.skewX, 0);
      expect(t.skewY, 0);
      expect(t.angle, 0);
    });

    test('zero pose at full strength is unscaled', () {
      final t = captionPlankTransform(
        const ModelHeadAnchor(position: Offset(5, 6)),
        const StageCaptionStyle(headFollowStrength: 100),
      );
      expect(t.position, const Offset(5, -9));
      expect((t.scaleX, t.scaleY, t.skewX, t.skewY, t.angle), (1.0, 1.0, 0.0, 0.0, 0.0));
    });
  });

  group('subChunkCaptionText', () {
    test('empty and whitespace-only yield no chunks', () {
      expect(subChunkCaptionText(''), isEmpty);
      expect(subChunkCaptionText('   \n\t '), isEmpty);
    });

    test('short text is one trimmed chunk', () {
      expect(subChunkCaptionText('  hello world  '), <String>['hello world']);
    });

    test('text exactly at max stays whole', () {
      final text = 'a' * 80;
      expect(subChunkCaptionText(text), <String>[text]);
    });

    test('custom maxChars keeps short input whole', () {
      expect(subChunkCaptionText('abc', maxChars: 3), <String>['abc']);
      expect(subChunkCaptionText('ab cd ef', maxChars: 3), <String>['ab', 'cd', 'ef']);
    });

    test('hard-slices a single word longer than maxChars without stack overflow', () {
      expect(
        subChunkCaptionText('abcdefgh', maxChars: 3),
        <String>['abc', 'def', 'gh'],
      );
      final mixed = subChunkCaptionText('hi abcdefghijklm bye', maxChars: 10);
      expect(mixed, <String>['hi', 'abcdefghij', 'klm bye']);
      for (final chunk in mixed) {
        expect(chunk.length, lessThanOrEqualTo(10));
      }
    });

    test('hard-slices an overlong URL (>80 chars) without stack overflow', () {
      final longUrl = 'https://example.com/${'segment/' * 12}end';
      expect(longUrl.length, greaterThan(80));
      final chunks = subChunkCaptionText('See $longUrl please');
      expect(chunks.length, greaterThan(1));
      for (final chunk in chunks) {
        expect(chunk.length, lessThanOrEqualTo(80));
      }
      expect(chunks.join(''), contains(longUrl));
      expect(chunks.first, startsWith('See'));
      expect(chunks.last, endsWith('please'));
    });


    test('long clause text packs at clause boundaries within max', () {
      final chunks = subChunkCaptionText(
        'Alpha bravo charlie delta. Echo foxtrot golf hotel india juliet kilo lima mike november.',
      );
      expect(chunks, hasLength(2));
      expect(chunks[0], 'Alpha bravo charlie delta.');
      expect(chunks[1], startsWith('Echo foxtrot'));
      for (final c in chunks) {
        expect(c.length, lessThanOrEqualTo(80));
        expect(c, isNot(contains('  ')));
      }
    });

    test('over-long clause is word-split and repacked', () {
      // No clause punctuation: one clause over max, split into words.
      final words = List<String>.generate(30, (i) => 'w$i');
      final chunks = subChunkCaptionText(words.join(' '));
      expect(chunks.length, greaterThan(1));
      expect(chunks.join(' '), words.join(' '));
      for (final c in chunks) {
        expect(c.length, lessThanOrEqualTo(80));
      }
    });

    test('multiple short clauses pack greedily up to max', () {
      final chunks = subChunkCaptionText(
        'One two. Three four. Five six. Seven eight nine ten eleven twelve thirteen fourteen.',
        maxChars: 30,
      );
      expect(chunks.length, greaterThan(1));
      for (final c in chunks) {
        expect(c.length, lessThanOrEqualTo(30));
      }
      expect(chunks.join(' '), contains('One two. Three four.'));
    });

    test('every clause punctuation kind splits', () {
      final chunks = subChunkCaptionText(
        'First part here, second part here! Third part here? Fourth part here; fifth part here: sixth part here~done now',
        maxChars: 20,
      );
      expect(chunks.length, greaterThan(3));
      expect(chunks.first, startsWith('First part'));
    });
  });

  group('visibility gates', () {
    testWidgets('empty snapshot renders nothing', (tester) async {
      await tester.pumpWidget(_wrap(caption: const StageCaptionSnapshot()));
      await tester.pump();
      expect(find.byType(Text), findsNothing);
      expect(_barContainer(), findsNothing);
      // The SizedBox.shrink placeholder is the only child rendered.
      expect(find.byType(SizedBox), findsWidgets);
    });

    testWidgets('head plank off hides even with text', (tester) async {
      await tester.pumpWidget(
        _wrap(caption: _snap('Hello there'), style: const StageCaptionStyle()),
      );
      await tester.pump();
      expect(find.text('Hello there'), findsNothing);
      expect(_plankText(), findsNothing);
    });

    testWidgets('disabled captions hide the plank', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Hello there'),
          style: _shownStyle(enabled: false),
        ),
      );
      await tester.pump();
      expect(find.text('Hello there'), findsNothing);
    });

    testWidgets('head docking alone shows the plank without headEnabled', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Docked caption'),
          style: _shownStyle(
            headEnabled: false,
            docking: StageCaptionDocking.head,
          ),
        ),
      );
      await tester.pump();
      expect(find.text('Docked caption'), findsOneWidget);
    });

    testWidgets('whitespace-only segment text renders nothing', (tester) async {
      await tester.pumpWidget(_wrap(caption: _snap('   ')));
      await tester.pump();
      expect(_plankText(), findsNothing);
      expect(_barContainer(), findsNothing);
    });

    testWidgets('toggling visibility on rebuild shows and hides', (tester) async {
      await tester.pumpWidget(
        _wrap(caption: _snap('Toggle me'), style: const StageCaptionStyle()),
      );
      await tester.pump();
      expect(find.text('Toggle me'), findsNothing);
      await tester.pumpWidget(_wrap(caption: _snap('Toggle me')));
      await tester.pump();
      expect(find.text('Toggle me'), findsOneWidget);
      await tester.pumpWidget(
        _wrap(caption: _snap('Toggle me'), style: const StageCaptionStyle()),
      );
      await tester.pump();
      expect(find.text('Toggle me'), findsNothing);
    });
  });

  group('text selection', () {
    testWidgets('renders the segment text centered', (tester) async {
      await tester.pumpWidget(_wrap(caption: _snap('Hello stage')));
      await tester.pump();
      final text = tester.widget<Text>(find.text('Hello stage'));
      expect(text.textAlign, TextAlign.center);
      expect(text.style!.fontWeight, FontWeight.w600);
      expect(text.style!.height, 1.35);
    });

    testWidgets('speakerText is used when there are no segments', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: const StageCaptionSnapshot(speakerText: 'Speaker only line'),
        ),
      );
      await tester.pump();
      expect(find.text('Speaker only line'), findsOneWidget);
    });

    testWidgets('active segment wins over earlier inactive ones', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: const StageCaptionSnapshot(
            segments: <CaptionSegment>[
              CaptionSegment(text: 'Old line'),
              CaptionSegment(text: 'Live line', isActive: true),
            ],
          ),
        ),
      );
      await tester.pump();
      expect(find.text('Live line'), findsOneWidget);
      expect(find.text('Old line'), findsNothing);
    });

    testWidgets('first segment is used when none is active', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: const StageCaptionSnapshot(
            segments: <CaptionSegment>[
              CaptionSegment(text: 'First fallback'),
              CaptionSegment(text: 'Second fallback'),
            ],
          ),
        ),
      );
      await tester.pump();
      expect(find.text('First fallback'), findsOneWidget);
      expect(find.text('Second fallback'), findsNothing);
    });

    testWidgets('segment text is trimmed before display', (tester) async {
      await tester.pumpWidget(_wrap(caption: _snap('  padded text  ')));
      await tester.pump();
      expect(find.text('padded text'), findsOneWidget);
      expect(find.text('  padded text  '), findsNothing);
    });
  });

  group('accent color', () {
    Future<Color?> accentOf(WidgetTester tester, String color) async {
      await tester.pumpWidget(_wrap(caption: _snap('Colored', color: color)));
      await tester.pump();
      return tester.widget<Text>(find.text('Colored')).style!.color;
    }

    ColorScheme schemeOf(WidgetTester tester) =>
        Theme.of(tester.element(find.byType(HeadTetheredCaption))).colorScheme;

    testWidgets('six-digit hex accent is applied', (tester) async {
      expect(await accentOf(tester, '#112233'), const Color(0xFF112233));
    });

    testWidgets('eight-digit hex accent is applied as ARGB', (tester) async {
      expect(await accentOf(tester, '#80112233'), const Color(0x80112233));
    });

    testWidgets('accent without hash and with surrounding space parses', (tester) async {
      expect(await accentOf(tester, ' 00FF00 '), const Color(0xFF00FF00));
    });

    testWidgets('uppercase hex parses', (tester) async {
      expect(await accentOf(tester, '#AABBCC'), const Color(0xFFAABBCC));
    });

    testWidgets('short hex falls back to onPrimary', (tester) async {
      final got = await accentOf(tester, '#FFF');
      expect(got, schemeOf(tester).onPrimary);
    });

    testWidgets('non-hex falls back to onPrimary', (tester) async {
      final got = await accentOf(tester, '#GGGGGG');
      expect(got, schemeOf(tester).onPrimary);
    });

    testWidgets('five-digit hex falls back to onPrimary', (tester) async {
      final got = await accentOf(tester, '12345');
      expect(got, schemeOf(tester).onPrimary);
    });

    testWidgets('empty accent falls back to onPrimary', (tester) async {
      final got = await accentOf(tester, '');
      expect(got, schemeOf(tester).onPrimary);
    });

    testWidgets('accent of an inactive segment is ignored', (tester) async {
      await tester.pumpWidget(_wrap(caption: _snap('Warm up')));
      await tester.pump();
      final scheme = schemeOf(tester);
      await tester.pumpWidget(
        _wrap(
          caption: const StageCaptionSnapshot(
            segments: <CaptionSegment>[
              CaptionSegment(text: 'Plain active', color: '#FF0000', isActive: true),
            ],
          ),
        ),
      );
      await tester.pump();
      // Active carries the color here, so this succeeds; the next test
      // pins the ignored-inactive path.
      expect(
        tester.widget<Text>(find.text('Plain active')).style!.color,
        const Color(0xFFFF0000),
      );
      expect(scheme.onPrimary, isNot(const Color(0xFFFF0000)));
    });

    testWidgets('color on a non-active segment does not leak', (tester) async {
      await tester.pumpWidget(_wrap(caption: _snap('Warm up')));
      await tester.pump();
      final scheme = schemeOf(tester);
      await tester.pumpWidget(
        _wrap(
          caption: const StageCaptionSnapshot(
            segments: <CaptionSegment>[
              CaptionSegment(text: 'Colored old', color: '#FF0000'),
              CaptionSegment(text: 'Uncolored active', isActive: true),
            ],
          ),
        ),
      );
      await tester.pump();
      expect(
        tester.widget<Text>(find.text('Uncolored active')).style!.color,
        scheme.onPrimary,
      );
    });
  });

  group('bar styling', () {
    testWidgets('bar is capped at 300 wide with plank padding', (tester) async {
      await tester.pumpWidget(_wrap(caption: _snap('Styled bar')));
      await tester.pump();
      final container = tester.widget<Container>(_barContainer());
      expect(container.constraints!.maxWidth, 300);
      final padding = container.padding! as EdgeInsets;
      expect(padding.left, 12);
      expect(padding.right, 12);
      expect(padding.top, 8);
      expect(padding.bottom, 8);
    });

    testWidgets('bar colors follow style alpha', (tester) async {
      await tester.pumpWidget(
        _wrap(caption: _snap('Translucent'), style: _shownStyle(opacity: 50)),
      );
      await tester.pump();
      final scheme =
          Theme.of(tester.element(find.byType(HeadTetheredCaption))).colorScheme;
      final decoration = tester.widget<Container>(_barContainer()).decoration! as BoxDecoration;
      expect(decoration.color, scheme.scrim.withValues(alpha: 0.5 * 0.85));
      expect(
        (decoration.border! as Border).top.color,
        scheme.onSurface.withValues(alpha: 0.5 * 0.12),
      );
      expect(decoration.borderRadius, BorderRadius.circular(12));
    });

    testWidgets('zero opacity makes the bar fully transparent', (tester) async {
      await tester.pumpWidget(
        _wrap(caption: _snap('Invisible ink'), style: _shownStyle(opacity: 0)),
      );
      await tester.pump();
      final scheme =
          Theme.of(tester.element(find.byType(HeadTetheredCaption))).colorScheme;
      final decoration = tester.widget<Container>(_barContainer()).decoration! as BoxDecoration;
      expect(decoration.color, scheme.scrim.withValues(alpha: 0));
    });
  });

  group('anchor positioning', () {
    Positioned positionedOf(WidgetTester tester) =>
        tester.widget<Positioned>(find.descendant(
          of: find.byType(HeadTetheredCaption),
          matching: find.byType(Positioned),
        ));

    testWidgets('null anchor centers on the surface top', (tester) async {
      await tester.pumpWidget(_wrap(caption: _snap('Centered')));
      await tester.pump();
      final p = positionedOf(tester);
      // 800 wide: center 400, clamped inside [162, 638]; offsetY 0 here,
      // anchor y=0 clamps up to the 12px margin.
      expect(p.left, 400 - 150);
      expect(p.top, 12);
      expect(p.width, 300);
    });

    testWidgets('custom anchor places the plank', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Anchored'),
          anchor: const ModelHeadAnchor(position: Offset(400, 100)),
        ),
      );
      await tester.pump();
      final p = positionedOf(tester);
      expect(p.left, 400 - 150);
      expect(p.top, 100);
    });

    testWidgets('anchor near the left edge clamps to the margin', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Left edge'),
          anchor: const ModelHeadAnchor(position: Offset(10, 50)),
        ),
      );
      await tester.pump();
      expect(positionedOf(tester).left, 12);
      expect(positionedOf(tester).top, 50);
    });

    testWidgets('anchor past the right edge clamps inside', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Right edge'),
          anchor: const ModelHeadAnchor(position: Offset(790, 50)),
        ),
      );
      await tester.pump();
      expect(positionedOf(tester).left, 800 - 150 - 12 - 150);
    });

    testWidgets('anchor above the surface clamps to the top margin', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Top edge'),
          anchor: const ModelHeadAnchor(position: Offset(400, -40)),
        ),
      );
      await tester.pump();
      expect(positionedOf(tester).top, 12);
    });

    testWidgets('head offsets shift the plank from the anchor', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Offset'),
          style: _shownStyle(headOffsetX: 30, headOffsetY: 25),
          anchor: const ModelHeadAnchor(position: Offset(400, 100)),
        ),
      );
      await tester.pump();
      final p = positionedOf(tester);
      expect(p.left, 430 - 150);
      expect(p.top, 125);
    });

    testWidgets('narrow surface still clamps x to the minimum', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Narrow'),
          width: 200,
          anchor: const ModelHeadAnchor(position: Offset(190, 40)),
        ),
      );
      await tester.pump();
      expect(positionedOf(tester).left, 12);
    });
  });

  group('transform application', () {
    Matrix4 transformOf(WidgetTester tester) => tester
        .widget<Transform>(
          find.descendant(
            of: find.byType(HeadTetheredCaption),
            matching: find.byType(Transform),
          ),
        )
        .transform;

    testWidgets('yaw drives skewX entry and stays scale-only on Y', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Skewed'),
          anchor: const ModelHeadAnchor(position: Offset(400, 100), yaw: 1),
        ),
      );
      await tester.pump();
      final m = transformOf(tester);
      // setEntry(0, 1, skewX) -> storage index 4; (1, 0, skewY) -> index 1.
      expect(m.storage[4], closeTo(0.10, 1e-9));
      expect(m.storage[1], 0);
      // scaleX = 1 - 0.18 at entry (0,0); style.scale 1.
      expect(m.storage[0], closeTo(0.82, 1e-9));
    });

    testWidgets('pitch drives skewY and scaleY', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Pitched'),
          anchor: const ModelHeadAnchor(position: Offset(400, 100), pitch: 1),
        ),
      );
      await tester.pump();
      final m = transformOf(tester);
      expect(m.storage[1], closeTo(-0.04, 1e-9));
      expect(m.storage[5], closeTo(1.04, 1e-9));
    });

    testWidgets('font scale multiplies the transform scale', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Big'),
          style: _shownStyle(fontSize: 200),
          anchor: const ModelHeadAnchor(position: Offset(400, 100)),
        ),
      );
      await tester.pump();
      final m = transformOf(tester);
      expect(m.storage[0], closeTo(2, 1e-9));
      expect(m.storage[5], closeTo(2, 1e-9));
    });

    testWidgets('zero follow strength ignores pose entirely', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Flat'),
          style: _shownStyle(headFollowStrength: 0),
          anchor: const ModelHeadAnchor(
            position: Offset(400, 100),
            yaw: 1,
            pitch: 1,
            roll: 1,
          ),
        ),
      );
      await tester.pump();
      final m = transformOf(tester);
      expect(m.storage[4], 0);
      expect(m.storage[1], 0);
      expect(m.storage[0], 1);
    });
  });

  group('reading-pace sub-chunking', () {
    const longText =
        'Alpha bravo charlie delta. Echo foxtrot golf hotel india juliet kilo lima mike november. Oscar papa quebec romeo sierra tango uniform victor whiskey xray yankee zulu.';

    testWidgets('long text shows only the first chunk initially', (tester) async {
      final chunks = subChunkCaptionText(longText);
      expect(chunks.length, greaterThan(1));
      await tester.pumpWidget(_wrap(caption: _snap(longText)));
      await tester.pump();
      expect(find.text(chunks.first), findsOneWidget);
      expect(find.text(chunks[1]), findsNothing);
      await _unmount(tester);
    });

    testWidgets('pacing advances chunk by chunk on the timer', (tester) async {
      final chunks = subChunkCaptionText(longText);
      await tester.pumpWidget(_wrap(caption: _snap(longText)));
      await tester.pump();
      expect(find.text(chunks.first), findsOneWidget);
      // Pump just past chunk 0's pacing delay (len*1000/16, min 1500ms) but
      // well before chunk 1's deadline, so exactly one advance happens.
      // (A blind 10s pump overshoots into chunk 2+.)
      await tester.pump(Duration(milliseconds: _paceDelayMs(chunks[0]) + 50));
      expect(find.text(chunks.first), findsNothing);
      expect(find.text(chunks[1]), findsOneWidget);
      await tester.pump(Duration(milliseconds: _paceDelayMs(chunks[1]) + 50));
      if (chunks.length > 2) {
        expect(find.text(chunks[1]), findsNothing);
        expect(find.text(chunks[2]), findsOneWidget);
      }
      await _unmount(tester);
    });

    testWidgets('short text does not page', (tester) async {
      await tester.pumpWidget(_wrap(caption: _snap('Short and sweet')));
      await tester.pump();
      await tester.pump(const Duration(seconds: 10));
      expect(find.text('Short and sweet'), findsOneWidget);
    });

    testWidgets('unchanged text keeps its chunk across rebuilds', (tester) async {
      final chunks = subChunkCaptionText(longText);
      await tester.pumpWidget(_wrap(caption: _snap(longText)));
      await tester.pump();
      await tester.pump(Duration(milliseconds: _paceDelayMs(chunks[0]) + 50));
      expect(find.text(chunks[1]), findsOneWidget);
      // Rebuild with identical text: chunk index is retained.
      await tester.pumpWidget(_wrap(caption: _snap(longText)));
      await tester.pump();
      expect(find.text(chunks[1]), findsOneWidget);
      await _unmount(tester);
    });

    testWidgets('new text resets to its first chunk', (tester) async {
      final chunks = subChunkCaptionText(longText);
      await tester.pumpWidget(_wrap(caption: _snap(longText)));
      await tester.pump();
      await tester.pump(Duration(milliseconds: _paceDelayMs(chunks[0]) + 50));
      expect(find.text(chunks[1]), findsOneWidget);
      await tester.pumpWidget(_wrap(caption: _snap('Bring fresh words now')));
      await tester.pump();
      expect(find.text('Bring fresh words now'), findsOneWidget);
      expect(find.text(chunks[1]), findsNothing);
    });

    testWidgets('switching to empty text hides the plank', (tester) async {
      await tester.pumpWidget(_wrap(caption: _snap('Will vanish')));
      await tester.pump();
      expect(find.text('Will vanish'), findsOneWidget);
      await tester.pumpWidget(
        _wrap(caption: const StageCaptionSnapshot(speakerText: ' ')),
      );
      await tester.pump();
      expect(find.text('Will vanish'), findsNothing);
      expect(_plankText(), findsNothing);
    });

    testWidgets('unmounting mid-pacing cancels the timer cleanly', (tester) async {
      await tester.pumpWidget(_wrap(caption: _snap(longText)));
      await tester.pump();
      await _unmount(tester);
      // Advancing fake time after dispose must not throw or resurrect text.
      await tester.pump(const Duration(seconds: 30));
      expect(find.byType(HeadTetheredCaption), findsNothing);
    });
  });
}
