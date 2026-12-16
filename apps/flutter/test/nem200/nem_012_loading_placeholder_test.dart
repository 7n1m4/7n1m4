// SPDX-License-Identifier: MIT

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/ui/loading_placeholder.dart';

const Key _shapeKey = ValueKey<String>('nem012-shape');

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

Widget _app(Widget body, {ThemeMode? themeMode}) => MaterialApp(
      theme: ThemeData.light(),
      darkTheme: ThemeData.dark(),
      themeMode: themeMode,
      home: Scaffold(body: body),
    );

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

Finder _pulse(WidgetTester tester) => find.descendant(
      of: find.byType(LoadingPlaceholder),
      matching: find.byType(FadeTransition),
    );

void main() {
  testWidgets('default render: child shape with default label and pulsing opacity',
      (tester) async {
    await tester.pumpWidget(_app(_subject()));

    expect(find.byType(LoadingPlaceholder), findsOneWidget);
    expect(find.bySemanticsLabel('Loading'), findsOneWidget);
    expect(tester.getSize(find.byKey(_shapeKey)), const Size(80, 40));
    expect(_pulse(tester), findsOneWidget);
    expect(_opacityValue(tester), closeTo(0.4, 0.001));
  });

  testWidgets('custom label/message announced instead of default',
      (tester) async {
    final SemanticsHandle semantics = tester.ensureSemantics();
    await tester.pumpWidget(_app(_subject(label: 'Initializing model')));

    expect(find.bySemanticsLabel('Initializing model'), findsOneWidget);
    expect(find.bySemanticsLabel('Loading'), findsNothing);
    semantics.dispose();
  });

  testWidgets('renders under light and dark theme modes',
      (tester) async {
    for (final ThemeMode mode in <ThemeMode>[ThemeMode.light, ThemeMode.dark]) {
      await tester.pumpWidget(_app(_subject(label: 'Loading'), themeMode: mode));

      expect(find.byType(LoadingPlaceholder), findsOneWidget);
      expect(find.bySemanticsLabel('Loading'), findsOneWidget);
      expect(_pulse(tester), findsOneWidget);
      expect(_opacityValue(tester), closeTo(0.4, 0.001));
    }
  });

  testWidgets('reduced motion shows static opacity instead of pulse',
      (tester) async {
    await tester.pumpWidget(_app(_subject(disableAnimations: true)));

    expect(_pulse(tester), findsNothing);
    expect(
      find.descendant(
        of: find.byType(LoadingPlaceholder),
        matching: find.byType(Opacity),
      ),
      findsOneWidget,
    );
  });

  testWidgets('clean dispose removes the placeholder and stops animation',
      (tester) async {
    await tester.pumpWidget(_app(_subject(label: 'Loading')));
    expect(find.byType(LoadingPlaceholder), findsOneWidget);

    await tester.pumpWidget(const MaterialApp(home: SizedBox()));
    expect(find.byType(LoadingPlaceholder), findsNothing);
    expect(_pulse(tester), findsNothing);
  });
}
