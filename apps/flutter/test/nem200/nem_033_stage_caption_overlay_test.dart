// SPDX-License-Identifier: MIT

// nem200: edge cases for StageCaptionOverlay public API.
//
// The widget is pure: it renders a StageCaptionSnapshot and never reads or
// writes daemon state. These tests exercise the overlay directly with
// material_ui MaterialApp, no daemon client or socket involved.

import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:anima_control/legacy/captions/stage_caption_overlay.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';

StageCaptionSnapshot _speakerOnly(String text) =>
    StageCaptionSnapshot(speakerText: text);

StageCaptionSnapshot _segments(List<CaptionSegment> segments) =>
    StageCaptionSnapshot(segments: segments);

Widget _wrap({
  required StageCaptionSnapshot caption,
  StageCaptionStyle style = const StageCaptionStyle(),
  EdgeInsets padding = const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
  double width = 800,
  double height = 600,
}) {
  return MaterialApp(
    home: Scaffold(
      body: SizedBox(
        width: width,
        height: height,
        child: StageCaptionOverlay(
          caption: caption,
          style: style,
          padding: padding,
        ),
      ),
    ),
  );
}

RenderParagraph _renderParagraphOf(WidgetTester tester, int index) =>
    tester.element(find.byType(RichText).at(index)).renderObject
        as RenderParagraph;

void main() {
  group('empty/hidden captions render nothing', () {
    testWidgets('empty snapshot paints no text', (tester) async {
      await tester.pumpWidget(_wrap(caption: const StageCaptionSnapshot()));
      expect(find.byType(Text), findsNothing);
    });

    testWidgets('whitespace-only speaker text paints no text', (
      tester,
    ) async {
      await tester.pumpWidget(_wrap(caption: _speakerOnly('   \t  ')));
      expect(find.byType(Text), findsNothing);
    });

    testWidgets('whitespace-only segments paint no text', (tester) async {
      await tester.pumpWidget(_wrap(
        caption: _segments(<CaptionSegment>[
          const CaptionSegment(text: '  '),
          const CaptionSegment(text: '\n\t '),
        ]),
      ));
      expect(find.byType(Text), findsNothing);
    });

    testWidgets('invisible style paints no text', (tester) async {
      await tester.pumpWidget(_wrap(
        caption: _speakerOnly('visible'),
        style: const StageCaptionStyle(enabled: false),
      ));
      expect(find.byType(Text), findsNothing);
    });

    testWidgets('head docking paints no bar text', (tester) async {
      await tester.pumpWidget(_wrap(
        caption: _speakerOnly('visible'),
        style: const StageCaptionStyle(docking: StageCaptionDocking.head),
      ));
      expect(find.byType(Text), findsNothing);
    });
  });

  group('active text display', () {
    testWidgets('speaker nameplate renders when there are no segments', (
      tester,
    ) async {
      await tester.pumpWidget(_wrap(caption: _speakerOnly('Anima')));
      // Speaker-only renders both the nameplate and the body text.
      expect(find.text('Anima'), findsNWidgets(2));
    });

    testWidgets('segments render joined text without speaker duplication', (
      tester,
    ) async {
      await tester.pumpWidget(_wrap(
        caption: _segments(<CaptionSegment>[
          const CaptionSegment(text: 'first'),
          const CaptionSegment(text: 'second'),
        ]),
      ));
      expect(find.text('first'), findsOneWidget);
      expect(find.text('second'), findsOneWidget);
      expect(find.text('first second'), findsNothing);
    });

    testWidgets('speaker and segments both render when both present', (
      tester,
    ) async {
      await tester.pumpWidget(_wrap(
        caption: const StageCaptionSnapshot(
          speakerText: 'Anima',
          segments: <CaptionSegment>[
            CaptionSegment(text: 'first'),
          ],
        ),
      ));
      expect(find.text('Anima'), findsOneWidget);
      expect(find.text('first'), findsOneWidget);
    });

    testWidgets('active segment is bold and takes a valid accent', (
      tester,
    ) async {
      await tester.pumpWidget(_wrap(
        caption: _segments(<CaptionSegment>[
          const CaptionSegment(text: 'first'),
          const CaptionSegment(text: 'second', color: '#FF0000', isActive: true),
        ]),
      ));
      final first = tester.widget<Text>(find.text('first'));
      final active = tester.widget<Text>(find.text('second'));
      expect(first.style?.fontWeight, FontWeight.w500);
      expect(active.style?.fontWeight, FontWeight.w700);
      expect(active.style?.color, const Color(0xFFFF0000));
    });

    testWidgets('inactive segment ignores even a valid accent', (
      tester,
    ) async {
      await tester.pumpWidget(_wrap(
        caption: _segments(<CaptionSegment>[
          const CaptionSegment(text: 'idle', color: '#FF0000'),
        ]),
      ));
      final widget = tester.widget<Text>(find.text('idle'));
      final scheme = Theme.of(
        tester.element(find.byType(StageCaptionOverlay)),
      ).colorScheme;
      expect(widget.style?.color, scheme.onPrimary);
      expect(widget.style?.fontWeight, FontWeight.w500);
    });

    testWidgets('a malformed accent falls back to the default color', (
      tester,
    ) async {
      await tester.pumpWidget(_wrap(
        caption: _segments(<CaptionSegment>[
          const CaptionSegment(text: 'bad', color: '#GGGGGG', isActive: true),
        ]),
      ));
      final text = tester.widget<Text>(find.text('bad'));
      final scheme = Theme.of(
        tester.element(find.byType(StageCaptionOverlay)),
      ).colorScheme;
      expect(text.style?.color, scheme.onPrimary);
      expect(text.style?.fontWeight, FontWeight.w700);
    });
  });

  group('docking and position options', () {
    testWidgets('bottom docking aligns to bottomCenter by default', (
      tester,
    ) async {
      await tester.pumpWidget(_wrap(
        caption: _segments(<CaptionSegment>[const CaptionSegment(text: 'hello')]),
      ));
      final align = tester.widget<Align>(
        find.descendant(
          of: find.byType(StageCaptionOverlay),
          matching: find.byType(Align),
        ).first,
      );
      expect(align.alignment, Alignment.bottomCenter);
    });

    testWidgets('top docking aligns to topCenter', (tester) async {
      await tester.pumpWidget(_wrap(
        caption: _segments(<CaptionSegment>[const CaptionSegment(text: 'hello')]),
        style: const StageCaptionStyle(docking: StageCaptionDocking.top),
      ));
      final align = tester.widget<Align>(
        find.descendant(
          of: find.byType(StageCaptionOverlay),
          matching: find.byType(Align),
        ).first,
      );
      expect(align.alignment, Alignment.topCenter);
    });

    testWidgets('font scale comes from the style fontSize', (tester) async {
      await tester.pumpWidget(_wrap(
        caption: _segments(<CaptionSegment>[const CaptionSegment(text: 'hello')]),
        style: const StageCaptionStyle(fontSize: 200),
      ));
      final transforms = tester.widgetList<Transform>(
        find.descendant(
          of: find.byType(StageCaptionOverlay),
          matching: find.byType(Transform),
        ),
      );
      expect(transforms, isNotEmpty);
      expect(transforms.first.transform.getMaxScaleOnAxis(), closeTo(2.0, 1e-9));
    });

    testWidgets('opacity tints the bar background', (tester) async {
      await tester.pumpWidget(_wrap(
        caption: _segments(<CaptionSegment>[const CaptionSegment(text: 'hello')]),
        style: const StageCaptionStyle(opacity: 100),
      ));
      final boxes = tester.widgetList<Container>(
        find.descendant(
          of: find.byType(StageCaptionOverlay),
          matching: find.byType(Container),
        ),
      );
      expect(boxes, isNotEmpty);
      final decoration = boxes.first.decoration as BoxDecoration;
      expect(decoration.color?.a, 0.85);
    });

    testWidgets('custom padding is applied to the bar', (tester) async {
      await tester.pumpWidget(_wrap(
        caption: _segments(<CaptionSegment>[const CaptionSegment(text: 'x')]),
        padding: const EdgeInsets.all(24),
      ));
      final boxes = tester.widgetList<Container>(
        find.descendant(
          of: find.byType(StageCaptionOverlay),
          matching: find.byType(Container),
        ),
      );
      expect(boxes.first.padding, const EdgeInsets.all(24));
    });
  });

  group('long text wrapping', () {
    testWidgets('long text wraps into multiple lines in a narrow bar', (
      tester,
    ) async {
      final long = 'word ' * 40;
      await tester.pumpWidget(MaterialApp(
        home: Scaffold(
          body: SizedBox(
            width: 200,
            height: 1200,
            child: SingleChildScrollView(
              child: StageCaptionOverlay(
                caption: StageCaptionSnapshot(speakerText: long.trim()),
              ),
            ),
          ),
        ),
      ));
      final narrow = _renderParagraphOf(tester, 0).textSize.height;
      await tester.pumpWidget(MaterialApp(
        home: Scaffold(
          body: SizedBox(
            width: 2000,
            height: 1200,
            child: SingleChildScrollView(
              child: StageCaptionOverlay(
                caption: StageCaptionSnapshot(speakerText: long.trim()),
              ),
            ),
          ),
        ),
      ));
      final wide = _renderParagraphOf(tester, 0).textSize.height;
      expect(narrow, greaterThan(wide));
    });
  });

  group('clean dispose', () {
    testWidgets('overlay disposes without error', (tester) async {
      await tester.pumpWidget(_wrap(caption: _speakerOnly('visible')));
      expect(find.text('visible'), findsNWidgets(2));
      await tester.pumpWidget(const SizedBox.shrink());
      // No exception thrown on dispose; pumping an empty widget settles it.
      expect(find.byType(Text), findsNothing);
    });

    testWidgets('overlay renders fresh caption after rebuild', (tester) async {
      await tester.pumpWidget(_wrap(caption: _speakerOnly('visible')));
      expect(find.text('visible'), findsNWidgets(2));
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpWidget(_wrap(caption: _speakerOnly('again')));
      expect(find.text('again'), findsNWidgets(2));
      expect(find.text('visible'), findsNothing);
    });
  });
}

