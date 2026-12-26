// SPDX-License-Identifier: MIT
// W248: uncovered branches in StageCaptionOverlay - whitespace-only text
// (line 43 SizedBox.shrink) and _parseAccent parsed==null (line 108),
// plus non-duplicate hardening for valid accents and long text.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:anima_control/legacy/captions/stage_caption_overlay.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';

void main() {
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

  testWidgets('W248 whitespace-only speaker text renders nothing', (
    tester,
  ) async {
    // speakerText non-empty so caption.isEmpty is false; join result is
    // whitespace-only, exercising text.trim().isEmpty -> SizedBox.shrink.
    await pumpOverlay(
      tester,
      caption: const StageCaptionSnapshot(speakerText: '   \t  '),
    );
    expect(find.byType(Text), findsNothing);
    // Shrink is the direct child of Scaffold body.
    expect(
      tester.widget<SizedBox>(
        find.descendant(
          of: find.byType(Scaffold),
          matching: find.byType(SizedBox),
        ),
      ).width,
      0.0,
    );
    expect(
      tester.widget<SizedBox>(
        find.descendant(
          of: find.byType(Scaffold),
          matching: find.byType(SizedBox),
        ),
      ).height,
      0.0,
    );
  });

  testWidgets('W248 whitespace-only segments render nothing', (tester) async {
    await pumpOverlay(
      tester,
      caption: const StageCaptionSnapshot(
        segments: <CaptionSegment>[
          CaptionSegment(text: '  '),
          CaptionSegment(text: '\n\t '),
        ],
      ),
    );
    expect(find.byType(Text), findsNothing);
  });

  testWidgets('W248 empty speaker with whitespace segment renders nothing', (
    tester,
  ) async {
    await pumpOverlay(
      tester,
      caption: const StageCaptionSnapshot(
        speakerText: '',
        segments: <CaptionSegment>[CaptionSegment(text: ' ')],
      ),
    );
    expect(find.byType(Text), findsNothing);
  });

  testWidgets(
    'W248 six-char non-hex accent hits parsed==null and falls back exactly',
    (tester) async {
      // '#GGGGGG'/'#12ZZ34' pass length check (6) but int.tryParse radix16
      // returns null -> _parseAccent returns null -> copyWith(color:null)
      // preserves body onPrimary. Distinct from existing 'not-a-color'
      // which fails the length check.
      for (final bad in <String>['#GGGGGG', '#12ZZ34', 'ZZZZZZ']) {
        await pumpOverlay(
          tester,
          caption: StageCaptionSnapshot(
            segments: <CaptionSegment>[
              CaptionSegment(text: 'accent-$bad', color: bad, isActive: true),
            ],
          ),
        );
        final widget = tester.widget<Text>(find.text('accent-$bad'));
        final scheme = Theme.of(
          tester.element(find.byType(StageCaptionOverlay)),
        ).colorScheme;
        expect(widget.style?.color, scheme.onPrimary, reason: bad);
        // Active styling still applied despite fallback color.
        expect(widget.style?.fontWeight, FontWeight.w700, reason: bad);
      }
    },
  );

  testWidgets('W248 valid 8-digit and hashless 6-digit accents parse exactly', (
    tester,
  ) async {
    await pumpOverlay(
      tester,
      caption: const StageCaptionSnapshot(
        segments: <CaptionSegment>[
          CaptionSegment(text: 'argb', color: '#80112233', isActive: true),
          CaptionSegment(text: 'plain', color: '112233', isActive: true),
          CaptionSegment(text: 'spaced', color: '  #445566  ', isActive: true),
        ],
      ),
    );
    expect(
      tester.widget<Text>(find.text('argb')).style?.color,
      const Color(0x80112233),
    );
    expect(
      tester.widget<Text>(find.text('plain')).style?.color,
      const Color(0xFF112233),
    );
    expect(
      tester.widget<Text>(find.text('spaced')).style?.color,
      const Color(0xFF445566),
    );
  });

  testWidgets('W248 inactive segment ignores even a valid accent', (
    tester,
  ) async {
    await pumpOverlay(
      tester,
      caption: const StageCaptionSnapshot(
        segments: <CaptionSegment>[
          CaptionSegment(text: 'idle', color: '#FF0000'),
        ],
      ),
    );
    final widget = tester.widget<Text>(find.text('idle'));
    final scheme = Theme.of(
      tester.element(find.byType(StageCaptionOverlay)),
    ).colorScheme;
    expect(widget.style?.color, scheme.onPrimary);
    expect(widget.style?.fontWeight, FontWeight.w500);
  });

  testWidgets('W248 long caption text renders verbatim in full', (
    tester,
  ) async {
    final long = 'word ' * 40; // 200 chars, trailing space trimmed content check below is widget data
    await pumpOverlay(
      tester,
      caption: StageCaptionSnapshot(speakerText: long.trim()),
    );
    expect(find.text(long.trim()), findsNWidgets(2)); // nameplate + body
    final body = tester.widget<Text>(find.text(long.trim()).last);
    expect(body.data, long.trim());
    expect(body.data!.length, 199);
  });

  testWidgets('W248 mixed whitespace and real segment text renders bar', (
    tester,
  ) async {
    // Joined text has real content, so trim check passes and segments render.
    await pumpOverlay(
      tester,
      caption: const StageCaptionSnapshot(
        segments: <CaptionSegment>[
          CaptionSegment(text: ' '),
          CaptionSegment(text: 'real'),
        ],
      ),
    );
    expect(find.text('real'), findsOneWidget);
    final bar = tester.widgetList<Container>(
      find.descendant(
        of: find.byType(StageCaptionOverlay),
        matching: find.byType(Container),
      ),
    );
    expect(bar, hasLength(1));
    expect(bar.single.decoration, isA<BoxDecoration>());
  });
}
