// SPDX-License-Identifier: MIT
// W249: default icons for actor/mic/atmosphere and top/bottom docking
// (stage_control_strip.dart lines 43-46, 95-96), not covered by
// test/stage_control_strip_test.dart (which covers stage/caption icons,
// left edge, custom iconFor, collapsed expand).

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/stage_control_strip.dart';
import 'package:anima_control/features/stage/stage_control_strip_state.dart';

void main() {
  Future<void> pumpStrip(
    WidgetTester tester,
    StageControlStripState state,
    void Function(StageStripAction) onAction,
  ) => tester.pumpWidget(
    MaterialApp(
      home: Scaffold(body: StageControlStrip(state: state, onAction: onAction)),
    ),
  );

  IconData iconForTooltip(WidgetTester tester, String tooltip) {
    // Match the IconButton by its own tooltip property: robust whether the
    // Tooltip widget sits above or below it in this material_ui build.
    final button = tester.widget<IconButton>(
      find.byWidgetPredicate(
        (widget) => widget is IconButton && widget.tooltip == tooltip,
      ),
    );
    return (button.icon as Icon).icon!;
  }

  testWidgets('default icon for actor is person_outline', (tester) async {
    await pumpStrip(
      tester,
      StageControlStripState(enabledButtons: {'actor'}),
      (_) {},
    );
    expect(find.byTooltip('actor'), findsOneWidget);
    expect(iconForTooltip(tester, 'actor'), Icons.person_outline);
    expect(find.byIcon(Icons.person_outline), findsOneWidget);
  });

  testWidgets('default icon for mic is mic_none', (tester) async {
    await pumpStrip(
      tester,
      StageControlStripState(enabledButtons: {'mic'}),
      (_) {},
    );
    expect(find.byTooltip('mic'), findsOneWidget);
    expect(iconForTooltip(tester, 'mic'), Icons.mic_none);
    expect(find.byIcon(Icons.mic_none), findsOneWidget);
  });

  testWidgets('default icon for atmosphere is palette_outlined', (tester) async {
    await pumpStrip(
      tester,
      StageControlStripState(enabledButtons: {'atmosphere'}),
      (_) {},
    );
    expect(find.byTooltip('atmosphere'), findsOneWidget);
    expect(iconForTooltip(tester, 'atmosphere'), Icons.palette_outlined);
    expect(find.byIcon(Icons.palette_outlined), findsOneWidget);
  });

  testWidgets('actor, mic and atmosphere render together in catalog order', (tester) async {
    await pumpStrip(
      tester,
      StageControlStripState(enabledButtons: {'atmosphere', 'actor', 'mic'}),
      (_) {},
    );
    final buttons = tester.widgetList<IconButton>(find.byType(IconButton)).toList();
    expect(buttons.map((b) => b.tooltip).toList(), ['actor', 'mic', 'atmosphere']);
    expect(
      buttons.map((b) => (b.icon as Icon).icon).toList(),
      [Icons.person_outline, Icons.mic_none, Icons.palette_outlined],
    );
    expect(find.byIcon(Icons.circle_outlined), findsNothing);
  });

  testWidgets('tapping mic reports mic id', (tester) async {
    final actions = <String>[];
    await pumpStrip(
      tester,
      StageControlStripState(enabledButtons: {'actor', 'mic', 'atmosphere'}),
      (a) => actions.add(a.buttonId),
    );
    await tester.tap(find.byTooltip('mic'));
    await tester.pump();
    expect(actions, ['mic']);
    await tester.tap(find.byTooltip('atmosphere'));
    await tester.pump();
    expect(actions, ['mic', 'atmosphere']);
    await tester.tap(find.byTooltip('actor'));
    await tester.pump();
    expect(actions, ['mic', 'atmosphere', 'actor']);
  });

  testWidgets('unknown enabled id renders no button and no default circle icon', (tester) async {
    // activeButtons filters to kStageStripCatalog, so the switch default
    // (circle_outlined, line 46) is unreachable via widget rendering.
    await pumpStrip(
      tester,
      StageControlStripState(enabledButtons: {'bogus', 'mic'}),
      (_) {},
    );
    expect(
      tester.widgetList<IconButton>(find.byType(IconButton)).map((b) => b.tooltip).toList(),
      ['mic'],
    );
    expect(find.byIcon(Icons.circle_outlined), findsNothing);
    expect(find.byIcon(Icons.mic_none), findsOneWidget);
  });

  testWidgets('top edge aligns strip to topCenter', (tester) async {
    await pumpStrip(
      tester,
      StageControlStripState(edge: StageStripEdge.top, enabledButtons: {'actor'}),
      (_) {},
    );
    final align = tester.widget<Align>(find.byType(Align).first);
    expect(align.alignment, Alignment.topCenter);
  });

  testWidgets('bottom edge aligns strip to bottomCenter', (tester) async {
    await pumpStrip(
      tester,
      StageControlStripState(edge: StageStripEdge.bottom, enabledButtons: {'atmosphere'}),
      (_) {},
    );
    final align = tester.widget<Align>(find.byType(Align).first);
    expect(align.alignment, Alignment.bottomCenter);
  });
}
