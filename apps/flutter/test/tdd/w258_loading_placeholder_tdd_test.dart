// SPDX-License-Identifier: MIT

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/ui/loading_placeholder.dart';

const Key _shapeKey = ValueKey<String>('w258-shape');

Widget _subject({
  bool disableAnimations = false,
  String label = 'Loading',
  Widget? child,
}) {
  return MediaQuery(
    data: MediaQueryData(disableAnimations: disableAnimations),
    child: LoadingPlaceholder(
      label: label,
      child: child ?? const SizedBox(key: _shapeKey, width: 80, height: 40),
    ),
  );
}

Widget _app(Widget body) => MaterialApp(home: Scaffold(body: body));

double _opacityValue(WidgetTester tester) {
  return tester
      .widget<FadeTransition>(
        find.descendant(
          of: find.byType(LoadingPlaceholder),
          matching: find.byType(FadeTransition),
        ),
      )
      .opacity
      .value;
}

void main() {
  testWidgets('custom label replaces the default Loading announcement',
      (tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    await tester.pumpWidget(_app(_subject(label: 'Fetching avatar')));

    expect(find.bySemanticsLabel('Fetching avatar'), findsOneWidget);
    expect(find.bySemanticsLabel('Loading'), findsNothing);
    semantics.dispose();
  });

  testWidgets('child semantics are excluded, only placeholder label announced',
      (tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    await tester.pumpWidget(
      _app(
        _subject(
          label: 'Outer label',
          child: Semantics(
            label: 'Inner secret',
            child: const SizedBox(key: _shapeKey, width: 10, height: 10),
          ),
        ),
      ),
    );

    expect(find.bySemanticsLabel('Outer label'), findsOneWidget);
    expect(find.bySemanticsLabel('Inner secret'), findsNothing);
    semantics.dispose();
  });

  testWidgets('pulse traces exact tween values over forward and reverse legs',
      (tester) async {
    await tester.pumpWidget(_app(_subject()));

    // Tween is 0.4 -> 1.0 over 1200ms, repeated in reverse.
    expect(_opacityValue(tester), closeTo(0.4, 0.001));

    await tester.pump(const Duration(milliseconds: 600));
    expect(_opacityValue(tester), closeTo(0.7, 0.001));

    await tester.pump(const Duration(milliseconds: 600));
    expect(_opacityValue(tester), closeTo(1.0, 0.001));

    await tester.pump(const Duration(milliseconds: 600));
    expect(_opacityValue(tester), closeTo(0.7, 0.001));

    await tester.pump(const Duration(milliseconds: 600));
    expect(_opacityValue(tester), closeTo(0.4, 0.001));
  });

  testWidgets('rebuild with new label and child updates both', (tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    await tester.pumpWidget(_app(_subject(label: 'First')));
    expect(find.bySemanticsLabel('First'), findsOneWidget);
    expect(tester.getSize(find.byKey(_shapeKey)), const Size(80, 40));

    await tester.pumpWidget(
      _app(
        _subject(
          label: 'Second',
          child: const SizedBox(key: _shapeKey, width: 200, height: 55),
        ),
      ),
    );

    expect(find.bySemanticsLabel('Second'), findsOneWidget);
    expect(find.bySemanticsLabel('First'), findsNothing);
    expect(tester.getSize(find.byKey(_shapeKey)), const Size(200, 55));
    semantics.dispose();
  });

  testWidgets('re-enabling motion after reduced motion resumes pulsing',
      (tester) async {
    await tester.pumpWidget(_app(_subject(disableAnimations: true)));
    expect(
      find.descendant(
        of: find.byType(LoadingPlaceholder),
        matching: find.byType(FadeTransition),
      ),
      findsNothing,
    );

    await tester.pumpWidget(_app(_subject(disableAnimations: false)));
    expect(
      find.descendant(
        of: find.byType(LoadingPlaceholder),
        matching: find.byType(FadeTransition),
      ),
      findsOneWidget,
    );

    final double before = _opacityValue(tester);
    await tester.pump(const Duration(milliseconds: 300));
    expect(_opacityValue(tester), isNot(equals(before)));
  });

  testWidgets('two placeholders announce independently and pulse together',
      (tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    await tester.pumpWidget(
      _app(
        Column(
          children: [
            _subject(label: 'Alpha loading'),
            _subject(label: 'Beta loading'),
          ],
        ),
      ),
    );

    expect(find.bySemanticsLabel('Alpha loading'), findsOneWidget);
    expect(find.bySemanticsLabel('Beta loading'), findsOneWidget);
    final Finder pulses = find.descendant(
      of: find.byType(LoadingPlaceholder),
      matching: find.byType(FadeTransition),
    );
    expect(pulses, findsNWidgets(2));

    final List<double> before = tester
        .widgetList<FadeTransition>(pulses)
        .map((FadeTransition t) => t.opacity.value)
        .toList();
    await tester.pump(const Duration(milliseconds: 300));
    final List<double> after = tester
        .widgetList<FadeTransition>(pulses)
        .map((FadeTransition t) => t.opacity.value)
        .toList();

    expect(after[0], isNot(equals(before[0])));
    expect(after[1], isNot(equals(before[1])));
    semantics.dispose();
  });

  testWidgets('unmount then remount starts a fresh placeholder',
      (tester) async {
    await tester.pumpWidget(_app(_subject(label: 'Mounted')));
    expect(find.byType(LoadingPlaceholder), findsOneWidget);

    await tester.pumpWidget(const MaterialApp(home: SizedBox()));
    expect(find.byType(LoadingPlaceholder), findsNothing);
    expect(
      find.descendant(
        of: find.byType(LoadingPlaceholder),
        matching: find.byType(FadeTransition),
      ),
      findsNothing,
    );

    await tester.pumpWidget(_app(_subject(label: 'Remounted')));
    expect(find.byType(LoadingPlaceholder), findsOneWidget);
    expect(_opacityValue(tester), closeTo(0.4, 0.001));
  });
}
