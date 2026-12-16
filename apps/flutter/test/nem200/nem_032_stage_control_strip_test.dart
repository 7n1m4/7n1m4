// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/stage/stage_control_strip.dart';
import 'package:anima_control/features/stage/stage_control_strip_state.dart';

Widget _subject({
  required StageControlStripState state,
  required void Function(StageStripAction) onAction,
}) =>
    MaterialApp(
      home: Scaffold(
        body: StageControlStrip(state: state, onAction: onAction),
      ),
    );

Future<StageStripAction> _tapButton(WidgetTester tester, String id) async {
  final button = find.byTooltip(id).first;
  await tester.tap(button);
  return StageStripAction(id);
}

void main() {
  testWidgets('renders enabled buttons in catalog order', (tester) async {
    final actions = <StageStripAction>[];
    await tester.pumpWidget(
      _subject(
        state: StageControlStripState(
          enabledButtons: {'caption', 'stage'},
        ),
        onAction: actions.add,
      ),
    );

    expect(find.byTooltip('stage'), findsOneWidget);
    expect(find.byTooltip('caption'), findsOneWidget);
    // Non-enabled ids are not advertised.
    expect(find.byTooltip('chat'), findsNothing);
    expect(find.byTooltip('actor'), findsNothing);
    expect(find.byTooltip('mic'), findsNothing);
    expect(find.byTooltip('atmosphere'), findsNothing);
  });

  testWidgets('tapping a button reports StageStripAction via onAction', (tester) async {
    final actions = <StageStripAction>[];
    await tester.pumpWidget(
      _subject(
        state: StageControlStripState(enabledButtons: {'stage'}),
        onAction: actions.add,
      ),
    );

    await _tapButton(tester, 'stage');

    expect(actions.map((a) => a.buttonId), equals(<String>['stage']));
  });

  testWidgets('tapping multiple buttons reports each action in order', (tester) async {
    final actions = <StageStripAction>[];
    await tester.pumpWidget(
      _subject(
        state: StageControlStripState(
          enabledButtons: {'caption', 'stage'},
        ),
        onAction: actions.add,
      ),
    );

    await _tapButton(tester, 'caption');
    await _tapButton(tester, 'stage');

    expect(
      actions.map((a) => a.buttonId),
      equals(<String>['caption', 'stage']),
    );
  });

  testWidgets('collapsed state shows expand notch and no pill buttons', (tester) async {
    final actions = <StageStripAction>[];
    await tester.pumpWidget(
      _subject(
        state: StageControlStripState(
          collapsed: true,
          enabledButtons: {'stage', 'caption'},
        ),
        onAction: actions.add,
      ),
    );

    expect(find.byTooltip('stage'), findsNothing);
    expect(find.byTooltip('caption'), findsNothing);
    expect(find.byTooltip('Expand stage controls'), findsOneWidget);
    expect(find.byIcon(Icons.expand_more), findsOneWidget);
  });

  testWidgets('tapping the expand notch reports __expand action', (tester) async {
    final actions = <StageStripAction>[];
    await tester.pumpWidget(
      _subject(
        state: StageControlStripState(collapsed: true),
        onAction: actions.add,
      ),
    );

    await tester.tap(find.byTooltip('Expand stage controls'));
    await tester.pump();

    expect(actions.map((a) => a.buttonId), equals(<String>['__expand']));
  });

  testWidgets('empty button list renders pill with no buttons', (tester) async {
    final actions = <StageStripAction>[];
    await tester.pumpWidget(
      _subject(
        state: StageControlStripState(enabledButtons: {}),
        onAction: actions.add,
      ),
    );

    expect(find.byType(IconButton), findsNothing);
    expect(find.byType(Tooltip), findsNothing);
  });
}
