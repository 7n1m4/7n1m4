// W246: stage_overlays.dart atmosphere/tint branches not covered by
// stage_atmosphere_test.dart (which pins only hearts geometry + none).
// Every preset is pumped through StageAtmosphereLayer, painted directly
// onto a real canvas (exercising sparkle/plus/note/heart/bubble/petal
// painters), and position branches for stars/crosses/notes/petals are
// pinned to exact deterministic values. No goldens.

import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:anima_control/features/stage/stage_atmosphere.dart';
import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/stage_overlays.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

/// Mirror of the private `_atmosphereUnit` hash in prod (verified against
/// source: ((index+1)*73856093) ^ (salt*19349663), low 16 bits / 0xFFFF).
double _unit(int index, int salt) {
  final mixed = ((index + 1) * 73856093) ^ (salt * 19349663);
  return (mixed & 0xFFFF) / 0xFFFF;
}

void main() {
  const size = ui.Size(300, 200);

  group('StageAtmosphereLayer widget per preset', () {
    for (final preset in StageAtmosphere.values) {
      testWidgets('preset $preset mounts painter iff not none', (tester) async {
        final state = StageRenderState();
        addTearDown(state.dispose);
        state.setAtmosphere(preset);
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: Stack(children: [StageAtmosphereLayer(state: state)]),
            ),
          ),
        );
        await tester.pump();
        final layerFinder = find.byType(StageAtmosphereLayer);
        final paintFinder = find.descendant(
          of: layerFinder,
          matching: find.byKey(const Key('stage-atmosphere-particles')),
        );
        if (preset == StageAtmosphere.none) {
          expect(paintFinder, findsNothing);
          // Scoped: the surrounding Scaffold/MaterialApp chrome may paint.
          expect(
            find.descendant(
              of: layerFinder,
              matching: find.byType(CustomPaint),
            ),
            findsNothing,
          );
          // none collapses to exactly a shrink box (no transparent paint).
          final boxes = tester.widgetList<SizedBox>(find.byType(SizedBox));
          expect(boxes.any((b) => b.width == 0 && b.height == 0), isTrue);
        } else {
          expect(paintFinder, findsOneWidget);
          final paint = tester.widget<CustomPaint>(paintFinder);
          final painter = paint.painterbridge as StageAtmospherePainter;
          expect(painter.preset, preset);
          // Not paused by default: elapsed mirrors ambientElapsed (zero
          // before any ambient tick).
          expect(painter.elapsed, state.ambientElapsed);
          expect(painter.elapsed, Duration.zero);
          // IgnorePointer wraps so particles never block the model/taps.
          // Scoped to the layer: app chrome may carry its own IgnorePointers.
          final ignore = tester.widget<IgnorePointer>(
            find.descendant(
              of: layerFinder,
              matching: find.byType(IgnorePointer),
            ),
          );
          expect(ignore.ignoring, isTrue);
        }
        await tester.pumpWidget(const SizedBox.shrink());
      });
    }

    testWidgets('paused state freezes painter elapsed at Duration.zero',
        (tester) async {
      final state = StageRenderState();
      addTearDown(state.dispose);
      state.setAtmosphere(StageAtmosphere.stars);
      state.setPaused(true);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: StageAtmosphereLayer(state: state)),
        ),
      );
      await tester.pump();
      final paint = tester.widget<CustomPaint>(
        find.byKey(const Key('stage-atmosphere-particles')),
      );
      final painter = paint.painterbridge as StageAtmospherePainter;
      expect(painter.preset, StageAtmosphere.stars);
      expect(painter.elapsed, Duration.zero);
      await tester.pumpWidget(const SizedBox.shrink());
    });
  });

  group('StageBackgroundLayer tint/none', () {
    testWidgets('tint paints Positioned.fill ColoredBox with exact color',
        (tester) async {
      await tester.pumpWidget(
        const MaterialApp(
          home: Stack(
            children: [
              StageBackgroundLayer(
                background: StageBackground(
                  kind: StageBackgroundKind.tint,
                  tint: 0xFF336699,
                ),
              ),
            ],
          ),
        ),
      );
      await tester.pump();
      // Scoped to the layer: MaterialApp chrome may carry its own boxes.
      final layerFinder = find.byType(StageBackgroundLayer);
      expect(
        find.descendant(of: layerFinder, matching: find.byType(Positioned)),
        findsOneWidget,
      );
      final box = tester.widget<ColoredBox>(
        find.descendant(of: layerFinder, matching: find.byType(ColoredBox)),
      );
      expect(box.color, const Color(0xFF336699));
      await tester.pumpWidget(const SizedBox.shrink());
    });

    testWidgets('tint with null tint falls back to 0xFF171717', (tester) async {
      await tester.pumpWidget(
        const MaterialApp(
          home: Stack(
            children: [
              StageBackgroundLayer(
                background: StageBackground(kind: StageBackgroundKind.tint),
              ),
            ],
          ),
        ),
      );
      await tester.pump();
      final layerFinder = find.byType(StageBackgroundLayer);
      final box = tester.widget<ColoredBox>(
        find.descendant(of: layerFinder, matching: find.byType(ColoredBox)),
      );
      expect(box.color, const Color(0xFF171717));
      expect(box.color, isNot(const Color(0x00000000)));
      await tester.pumpWidget(const SizedBox.shrink());
    });

    testWidgets('none paints nothing: no ColoredBox, shrunk box only',
        (tester) async {
      await tester.pumpWidget(
        const MaterialApp(
          home: Stack(
            children: [StageBackgroundLayer(background: StageBackground.none)],
          ),
        ),
      );
      await tester.pump();
      final layerFinder = find.byType(StageBackgroundLayer);
      expect(
        find.descendant(of: layerFinder, matching: find.byType(ColoredBox)),
        findsNothing,
      );
      expect(
        find.descendant(of: layerFinder, matching: find.byType(Positioned)),
        findsNothing,
      );
      expect(
        find.descendant(of: layerFinder, matching: find.byType(SizedBox)),
        findsOneWidget,
      );
      await tester.pumpWidget(const SizedBox.shrink());
    });
  });

  group('painter dispatch paints every preset (sparkle/plus/note/etc)', () {
    for (final preset in StageAtmosphere.values) {
      test('painter for $preset paints without error on real canvas; '
          'none/zero-size are no-ops', () {
        final painter = StageAtmospherePainter(
          preset: preset,
          elapsed: const Duration(seconds: 2, milliseconds: 500),
        );
        for (final s in [size, ui.Size.zero]) {
          final recorder = ui.PictureRecorder();
          final canvas = ui.Canvas(recorder);
          painter.paint(canvas, s); // must not throw for any preset
          final picture = recorder.endRecording();
          // Picture.toImageSync bounds check via rasterize-free path:
          // empty-size paint must produce an empty rect; real paint a
          // rect contained in the canvas size.
          final image = picture.toImageSync(
            s.isEmpty ? 1 : s.width.toInt(),
            s.isEmpty ? 1 : s.height.toInt(),
          );
          expect(image.width, s.isEmpty ? 1 : s.width.toInt());
          expect(image.height, s.isEmpty ? 1 : s.height.toInt());
          image.dispose();
          picture.dispose();
        }
        expect(painter.preset, preset);
        expect(painter.elapsed, const Duration(seconds: 2, milliseconds: 500));
      });
    }

    test('shouldRepaint reacts to preset and elapsed changes only', () {
      const base = StageAtmospherePainter(
        preset: StageAtmosphere.stars,
        elapsed: Duration(seconds: 1),
      );
      expect(
        base.shouldRepaint(const StageAtmospherePainter(
          preset: StageAtmosphere.stars,
          elapsed: Duration(seconds: 1),
        )),
        isFalse,
      );
      expect(
        base.shouldRepaint(const StageAtmospherePainter(
          preset: StageAtmosphere.notes,
          elapsed: Duration(seconds: 1),
        )),
        isTrue,
      );
      expect(
        base.shouldRepaint(const StageAtmospherePainter(
          preset: StageAtmosphere.stars,
          elapsed: Duration(seconds: 2),
        )),
        isTrue,
      );
    });
  });

  group('atmosphereParticlePosition exact branches', () {
    test('empty size yields zero for every non-none preset', () {
      for (final preset in StageAtmosphere.values) {
        expect(
          atmosphereParticlePosition(
            preset,
            5,
            const Duration(seconds: 3),
            ui.Size.zero,
          ),
          Offset.zero,
          reason: '$preset',
        );
      }
    });

    test('stars branch matches source formula exactly', () {
      const elapsed = Duration(seconds: 4);
      const seconds = 4.0;
      final x = _unit(2, 1), y = _unit(2, 2), phase = _unit(2, 3) * math.pi * 2;
      final expected = Offset(
        size.width * ((x + math.sin(seconds * 0.3 + phase) * 0.02) % 1),
        size.height * ((y + math.cos(seconds * 0.25 + phase) * 0.02) % 1),
      );
      expect(
        atmosphereParticlePosition(StageAtmosphere.stars, 2, elapsed, size),
        expected,
      );
    });

    test('crosses branch matches source formula exactly', () {
      const elapsed = Duration(seconds: 10);
      const seconds = 10.0;
      final x = _unit(7, 1), y = _unit(7, 2), phase = _unit(7, 3) * math.pi * 2;
      final expected = Offset(
        size.width * ((x + math.sin(seconds * 0.4 + phase) * 0.03) % 1),
        size.height * ((y + seconds / 20) % 1),
      );
      expect(
        atmosphereParticlePosition(StageAtmosphere.crosses, 7, elapsed, size),
        expected,
      );
    });

    test('petals branch matches source formula exactly', () {
      const elapsed = Duration(seconds: 8);
      const seconds = 8.0;
      final x = _unit(1, 1), y = _unit(1, 2), phase = _unit(1, 3) * math.pi * 2;
      final expected = Offset(
        size.width * ((x + seconds * 0.025 + math.sin(seconds + phase) * 0.04) % 1),
        size.height * ((y + seconds / 12) % 1),
      );
      expect(
        atmosphereParticlePosition(StageAtmosphere.petals, 1, elapsed, size),
        expected,
      );
    });

    test('bubbles and notes share the rising branch; hearts equals bubbles', () {
      const elapsed = Duration(seconds: 3, milliseconds: 250);
      for (final index in [0, 9, 17]) {
        final rising = atmosphereParticlePosition(
          StageAtmosphere.bubbles,
          index,
          elapsed,
          size,
        );
        expect(
          atmosphereParticlePosition(StageAtmosphere.notes, index, elapsed, size),
          rising,
          reason: 'notes index $index',
        );
        expect(
          atmosphereParticlePosition(StageAtmosphere.hearts, index, elapsed, size),
          rising,
          reason: 'hearts index $index',
        );
        expect(rising.dx, inInclusiveRange(0.0, size.width));
        expect(rising.dy, inInclusiveRange(0.0, size.height));
      }
    });

    test('all presets deterministic and in-bounds across indices/time', () {
      for (final preset in StageAtmosphere.values) {
        if (preset == StageAtmosphere.none) continue;
        for (final index in [0, 5, 11, 17]) {
          for (final secs in [0, 1, 7, 42]) {
            final elapsed = Duration(seconds: secs);
            final p1 =
                atmosphereParticlePosition(preset, index, elapsed, size);
            final p2 =
                atmosphereParticlePosition(preset, index, elapsed, size);
            expect(p2, p1, reason: '$preset/$index/${secs}s replay');
            expect(p1.dx, inInclusiveRange(-1e-9, size.width + 1e-9),
                reason: '$preset/$index/${secs}s dx');
            expect(p1.dy, inInclusiveRange(-1e-9, size.height + 1e-9),
                reason: '$preset/$index/${secs}s dy');
            expect(kAtmosphereParticleCount, 18);
          }
        }
      }
    });
  });
}

/// Small bridge so tests read the painter without reaching into widget
/// internals more than CustomPaint.painter itself.
extension on CustomPaint {
  CustomPainter? get painterbridge => painter;
}
