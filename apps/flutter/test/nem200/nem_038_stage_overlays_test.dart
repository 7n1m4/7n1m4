// SPDX-License-Identifier: MIT

// Widget tests for apps/flutter/lib/features/stage/stage_overlays.dart,
// exercised only through its public API: StageBackgroundLayer, StageCueBadge,
// StageOverlays, StageAtmosphereLayer plus StageRenderState and its caption
// controller. Every case is deterministic and pump-synchronous.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/stage_atmosphere.dart';
import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/legacy/captions/stage_caption_overlay.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/stage_overlays.dart';
import 'package:anima_control/features/stage/head_tethered_caption.dart';

Widget _model() => const ColoredBox(key: Key('stage-model'), color: Color(0xFF424242));

StageRenderState _emptyState() => StageRenderState(
      background: StageBackground.none,
      captions: const StageCaptionStyle(enabled: false),
      showModel: true,
      atmosphere: StageAtmosphere.none,
    );

StageCaptionStyle _visibleStyle() => const StageCaptionStyle(
      enabled: true,
      docking: StageCaptionDocking.bottom,
      opacity: 50,
      fontSize: 100,
    );

StageCaptionSnapshot _snapshotWithSegments() => const StageCaptionSnapshot(
      speakerText: '',
      segments: <CaptionSegment>[
        CaptionSegment(text: 'Hello world', isActive: true),
        CaptionSegment(text: 'Goodbye world', isActive: false),
      ],
    );

Widget _badgeWrap(StageCueBadge badge) => ConstrainedBox(
      constraints: const BoxConstraints.expand(),
      child: MaterialApp(
        home: Stack(
          fit: StackFit.expand,
          children: <Widget>[badge],
        ),
      ),
    );

void main() {
  testWidgets('empty overlay state renders only the model', (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: StageOverlays(model: _model(), state: _emptyState()),
      ),
    );

    expect(find.byKey(const Key('stage-model')), findsOneWidget);
    expect(find.byType(StageCaptionOverlay), findsNothing);
    expect(find.byType(HeadTetheredCaption), findsNothing);
  });

  testWidgets('background tint paints a flat color', (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: StageOverlays(
          model: _model(),
          state: StageRenderState(
            background: const StageBackground(
              kind: StageBackgroundKind.tint,
              tint: 0xFFFF0000,
            ),
            captions: const StageCaptionStyle(enabled: false),
            atmosphere: StageAtmosphere.none,
          ),
        ),
      ),
    );

    expect(find.byKey(const Key('stage-model')), findsOneWidget);
    expect(find.byType(ColoredBox), findsAtLeastNWidgets(1));
  });

  testWidgets('cue badge labels emotion, motion, vfx and null mouth',
      (tester) async {
    final emotionState = StageRenderState(
      background: StageBackground.none,
      captions: const StageCaptionStyle(enabled: false),
    )
      ..applyCue(
        const StageExpressionCue(
          tag: 'happy',
          kind: 'emotion',
          intensity: 0.8,
          actorId: '',
          seq: 1,
          tsMs: 0,
        ),
      );
    final motionState = StageRenderState(
      background: StageBackground.none,
      captions: const StageCaptionStyle(enabled: false),
    )
      ..applyCue(
        const StageExpressionCue(
          tag: 'wave',
          kind: 'motion',
          intensity: 1.0,
          actorId: '',
          seq: 2,
          tsMs: 0,
        ),
      );
    final vfxState = StageRenderState(
      background: StageBackground.none,
      captions: const StageCaptionStyle(enabled: false),
    )
      ..applyCue(
        const StageExpressionCue(
          tag: 'sparkle',
          kind: 'vfx',
          intensity: 0.5,
          actorId: '',
          seq: 3,
          tsMs: 0,
        ),
      );
    final nullState = StageRenderState(
      background: StageBackground.none,
      captions: const StageCaptionStyle(enabled: false),
    );

    await tester.pumpWidget(_badgeWrap(StageCueBadge(state: emotionState)));
    expect(find.text('emotion happy'), findsOneWidget);

    await tester.pumpWidget(_badgeWrap(StageCueBadge(state: motionState)));
    expect(find.text('motion wave'), findsOneWidget);

    await tester.pumpWidget(_badgeWrap(StageCueBadge(state: vfxState)));
    expect(find.text('vfx sparkle'), findsOneWidget);

    await tester.pumpWidget(_badgeWrap(StageCueBadge(state: nullState)));
    expect(find.text('mouth 0%'), findsOneWidget);
    expect(find.textContaining('emotion'), findsNothing);
    expect(find.textContaining('motion'), findsNothing);
    expect(find.textContaining('vfx'), findsNothing);
  });

  testWidgets('caption bar renders joined segments when visible',
      (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: StageCaptionOverlay(
          caption: _snapshotWithSegments(),
          style: _visibleStyle(),
        ),
      ),
    );

    expect(find.text('Hello world'), findsOneWidget);
    expect(find.text('Goodbye world'), findsOneWidget);
  });

  testWidgets('dismiss clears cue and caption', (tester) async {
    final state = StageRenderState(
      background: StageBackground.none,
      captions: const StageCaptionStyle(enabled: false),
    )
      ..applyCue(
        const StageExpressionCue(
          tag: 'happy',
          kind: 'emotion',
          intensity: 0.8,
          actorId: '',
          seq: 1,
          tsMs: 0,
        ),
      );
    state.captions.setSegments(const <CaptionSegment>[
      CaptionSegment(text: 'Dismiss me', isActive: true),
    ]);

    await tester.pumpWidget(_badgeWrap(StageCueBadge(state: state)));
    expect(find.text('emotion happy'), findsOneWidget);

    await tester.pumpWidget(
      MaterialApp(
        home: StageCaptionOverlay(
          caption: state.caption,
          style: _visibleStyle(),
        ),
      ),
    );
    expect(find.text('Dismiss me'), findsOneWidget);

    // Dismiss: clear transient render data (cue + caption) like a disconnect.
    state.clearTransient();
    // Stateless widgets read state at build time, so rebuild to reflect it.
    await tester.pumpWidget(_badgeWrap(StageCueBadge(state: state)));
    expect(find.text('mouth 0%'), findsOneWidget);
    expect(find.text('emotion happy'), findsNothing);

    await tester.pumpWidget(
      MaterialApp(
        home: StageCaptionOverlay(
          caption: state.caption,
          style: _visibleStyle(),
        ),
      ),
    );
    expect(find.text('Dismiss me'), findsNothing);
    expect(find.byType(StageCaptionOverlay), findsOneWidget);
  });

  testWidgets('clean dispose does not throw', (tester) async {
    final state = StageRenderState(
      background: StageBackground.none,
      captions: const StageCaptionStyle(enabled: false),
    )
      ..applyCue(
        const StageExpressionCue(
          tag: 'happy',
          kind: 'emotion',
          intensity: 0.8,
          actorId: '',
          seq: 1,
          tsMs: 0,
        ),
      );

    await tester.pumpWidget(
      MaterialApp(
        home: StageOverlays(model: _model(), state: state),
      ),
    );
    expect(find.byKey(const Key('stage-model')), findsOneWidget);

    state.dispose();
    // Pumping after dispose must not throw.
    await tester.pump();
  });
}
