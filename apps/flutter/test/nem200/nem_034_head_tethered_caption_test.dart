// SPDX-License-Identifier: MIT
// nem200: edge cases for HeadTetheredCaption (viewport-edge clamping, empty
// text hidden, long multi-line text, clean dispose).

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/stage/head_tethered_caption.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';

StageCaptionStyle _plankStyle() => const StageCaptionStyle(
  enabled: true,
  headEnabled: true,
  opacity: 50,
  fontSize: 100,
);

StageCaptionSnapshot _snap(String text, {bool active = true}) =>
    StageCaptionSnapshot(
      segments: <CaptionSegment>[
        CaptionSegment(text: text, isActive: active),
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
          style: style ?? _plankStyle(),
          anchor: anchor,
        ),
      ),
    ),
  );
}

Positioned _positioned(WidgetTester tester) => tester.widget<Positioned>(
  find.descendant(
    of: find.byType(HeadTetheredCaption),
    matching: find.byType(Positioned),
  ),
);

Finder _plankText(WidgetTester tester) => find.descendant(
  of: find.byType(HeadTetheredCaption),
  matching: find.byType(Text),
);

Future<void> _unmount(WidgetTester tester) async {
  await tester.pumpWidget(const MaterialApp(home: SizedBox.shrink()));
  await tester.pump();
}

void main() {
  group('HeadTetheredCaption edge cases', () {
    testWidgets('clamps plank to the left viewport edge', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Left edge text'),
          anchor: const ModelHeadAnchor(position: Offset(10, 50)),
        ),
      );
      await tester.pump();
      // minX = halfWidth(150) + margin(12) = 162; left = 162 - 150 = 12.
      // Default headOffsetY (-15) shifts top from 50 to 35.
      expect(_positioned(tester).left, 12);
      expect(_positioned(tester).top, 35);
    });

    testWidgets('clamps plank to the right viewport edge', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Right edge text'),
          anchor: const ModelHeadAnchor(position: Offset(790, 50)),
        ),
      );
      await tester.pump();
      // maxX = 800 - 150 - 12 = 638; clamp(790, 162, 638) = 638; left = 488.
      // Default headOffsetY (-15) shifts top from 50 to 35.
      expect(_positioned(tester).left, 800 - 150 - 12 - 150);
      expect(_positioned(tester).top, 35);
    });

    testWidgets('clamps plank to the top viewport margin', (tester) async {
      await tester.pumpWidget(
        _wrap(
          caption: _snap('Top edge text'),
          anchor: const ModelHeadAnchor(position: Offset(400, -40)),
        ),
      );
      await tester.pump();
      // Negative dy clamps up to the margin.
      expect(_positioned(tester).top, 12);
      // x = clamp(400, 162, 638) = 400; left = 250.
      expect(_positioned(tester).left, 250);
    });

    testWidgets('hides the plank when text is empty', (tester) async {
      await tester.pumpWidget(_wrap(caption: const StageCaptionSnapshot()));
      await tester.pump();
      expect(_plankText(tester), findsNothing);
      expect(
        find.descendant(
          of: find.byType(HeadTetheredCaption),
          matching: find.byType(Positioned),
        ),
        findsNothing,
      );
    });

    testWidgets('renders long multi-line text without crashing and chunks it',
        (tester) async {
      final long = List<String>.generate(6, (i) {
        return 'Line ${i + 1}: abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ';
      }).join('\n');
      await tester.pumpWidget(_wrap(caption: _snap(long)));
      await tester.pump();
      expect(_plankText(tester), findsOneWidget);
      final chunks = subChunkCaptionText(long);
      expect(chunks, isNotEmpty);
      for (final chunk in chunks) {
        expect(chunk.length, lessThanOrEqualTo(80));
      }
      expect(find.text(chunks.first), findsOneWidget);
    });

    testWidgets('cancels the pacing timer on dispose without throwing',
        (tester) async {
      const long =
          'Alpha bravo charlie delta. Echo foxtrot golf hotel india juliet kilo lima mike november.';
      await tester.pumpWidget(_wrap(caption: _snap(long)));
      await tester.pump();
      expect(find.byType(HeadTetheredCaption), findsOneWidget);
      await _unmount(tester);
      // Advancing fake time after dispose must not throw or resurrect text.
      await tester.pump(const Duration(seconds: 30));
      expect(find.byType(HeadTetheredCaption), findsNothing);
    });
  });
}
