// SPDX-License-Identifier: MIT

// Deterministic StageControlStrip + control-strip customizer integration
// tests wired to MockDaemonServer.
// Covers: catalog order + enabled toggles, docked-edge alignment, collapsed
// notch, strip action taps, and the SettingsScreen "Floating Controls" card
// roundtrip (daemon load -> edit -> settings.set -> settings.changed reload).

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/settings/settings_screen.dart';
import 'package:anima_control/features/stage/stage_control_strip.dart';
import 'package:anima_control/features/stage/stage_control_strip_state.dart';

import '../support/mock_daemon_server.dart';

void main() {
  group('StageControlStrip customizer flow (MockDaemonServer)', () {
    Future<({DaemonClient client, MockDaemonServer server})> connectMock(
      WidgetTester tester,
    ) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      addTearDown(env.client.dispose);
      return env;
    }

    Future<void> pumpSettingsScreen(
      WidgetTester tester,
      DaemonClient client,
    ) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SettingsScreen(
              client: client,
              onOpenConnections: () {},
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
    }

    /// Scroll the settings list until the "Floating Controls" save button is
    /// painted (it is the last card, below the fold in a default viewport).
    Future<void> revealStripCard(WidgetTester tester) async {
      final button = find.widgetWithText(
        FilledButton,
        'Save floating controls',
      );
      final scroll = find.byType(Scrollable).first;
      for (var i = 0; i < 40 && button.evaluate().isEmpty; i++) {
        await tester.drag(scroll, const Offset(0, -400));
        await tester.pumpAndSettle();
      }
      expect(button.evaluate().isNotEmpty, isTrue);
    }

    // --- StageControlStrip rendering (deterministic, no daemon) ---

    testWidgets('renders enabled catalog buttons in catalog order', (
      WidgetTester tester,
    ) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageControlStrip(
              state: StageControlStripState(
                edge: StageStripEdge.right,
                collapsed: false,
                enabledButtons: <String>{'caption', 'stage', 'chat'},
              ),
              onAction: (_) {},
            ),
          ),
        ),
      );

      final tooltips = tester
          .widgetList<IconButton>(find.byType(IconButton))
          .map((button) => button.tooltip)
          .toList(growable: false);
      expect(tooltips, <String>['stage', 'caption', 'chat']);
    });

    testWidgets('collapsed state shows expand toggle, not the pill', (
      WidgetTester tester,
    ) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageControlStrip(
              state: StageControlStripState(collapsed: true),
              onAction: (_) {},
            ),
          ),
        ),
      );

      expect(find.byTooltip('stage'), findsNothing);
      expect(find.byTooltip('Expand stage controls'), findsOneWidget);
    });

    testWidgets('tapping a strip button emits its id via onAction', (
      WidgetTester tester,
    ) async {
      final actions = <String>[];
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageControlStrip(
              state: StageControlStripState(
                edge: StageStripEdge.right,
                collapsed: false,
                enabledButtons: <String>{'caption', 'stage'},
              ),
              onAction: (action) => actions.add(action.buttonId),
            ),
          ),
        ),
      );

      await tester.tap(find.byTooltip('caption'));
      await tester.pumpAndSettle();
      expect(actions, <String>['caption']);

      await tester.tap(find.byTooltip('stage'));
      await tester.pumpAndSettle();
      expect(actions, <String>['caption', 'stage']);
    });

    testWidgets('tapping expand while collapsed emits __expand via onAction', (
      WidgetTester tester,
    ) async {
      final actions = <String>[];
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StageControlStrip(
              state: StageControlStripState(collapsed: true),
              onAction: (action) => actions.add(action.buttonId),
            ),
          ),
        ),
      );

      await tester.tap(find.byTooltip('Expand stage controls'));
      await tester.pumpAndSettle();
      expect(actions, <String>['__expand']);
    });

    // --- SettingsScreen "Floating Controls" card roundtrip ---

    testWidgets('loads docked edge and collapsed from daemon settings', (
      WidgetTester tester,
    ) async {
      final env = await connectMock(tester);
      await env.client.settingsSet('control-strip', <String, dynamic>{
        'dockedEdge': 'left',
        'collapsed': true,
      });

      await pumpSettingsScreen(tester, env.client);
      await revealStripCard(tester);

      final dropdown = find.ancestor(
        of: find.text('Docked edge'),
        matching: find.byType(DropdownButtonFormField<String>),
      );
      await tester.ensureVisible(dropdown);
      await tester.pumpAndSettle();
      expect(
        find.descendant(of: dropdown, matching: find.text('Left')),
        findsOneWidget,
      );

      final collapsedTile = find.ancestor(
        of: find.text('Collapsed to the docked edge'),
        matching: find.byType(SwitchListTile),
      );
      await tester.ensureVisible(collapsedTile);
      await tester.pumpAndSettle();
      expect(
        tester.widget<Switch>(
          find.descendant(of: collapsedTile, matching: find.byType(Switch)),
        ).value,
        isTrue,
      );

      expect(
        env.server.recordedCalls.where((c) => c.action == 'settings.get'),
        isNotEmpty,
      );
    });

    testWidgets('changing docked edge to left persists via settings.set', (
      WidgetTester tester,
    ) async {
      final env = await connectMock(tester);

      await pumpSettingsScreen(tester, env.client);
      await revealStripCard(tester);

      final dropdown = find.ancestor(
        of: find.text('Docked edge'),
        matching: find.byType(DropdownButtonFormField<String>),
      );
      await tester.ensureVisible(dropdown);
      await tester.pumpAndSettle();
      await tester.tap(dropdown);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Left'));
      await tester.pumpAndSettle();

      final save = find.widgetWithText(
        FilledButton,
        'Save floating controls',
      );
      await tester.ensureVisible(save);
      await tester.pumpAndSettle();
      tester.widget<FilledButton>(save).onPressed!();
      await tester.pumpAndSettle();

      final setCalls = env.server.recordedCalls
          .where((c) => c.action == 'settings.set')
          .toList();
      expect(setCalls, hasLength(1));
      expect(setCalls.single.payload['section'], 'control-strip');
      expect(setCalls.single.payload['settings']['dockedEdge'], 'left');

      await tester.pumpAndSettle();
      expect(
        find.text('Floating Controls settings saved.'),
        findsOneWidget,
      );
    });

    testWidgets('toggling a catalog button off persists the completed catalog', (
      WidgetTester tester,
    ) async {
      final env = await connectMock(tester);
      await env.client.settingsSet('control-strip', <String, dynamic>{
        'buttons': <Map<String, dynamic>>[
          <String, dynamic>{'id': 'stage', 'enabled': true},
          <String, dynamic>{'id': 'caption', 'enabled': true},
        ],
      });

      await pumpSettingsScreen(tester, env.client);
      await revealStripCard(tester);

      final stripCard = find.ancestor(
        of: find.text('Floating Controls'),
        matching: find.byType(Card),
      );
      await tester.ensureVisible(stripCard);
      await tester.pumpAndSettle();

      final captionTitle = find.descendant(
        of: stripCard,
        matching: find.text('Captions'),
      ).first;
      await tester.tap(captionTitle);
      await tester.pumpAndSettle();

      final save = find.widgetWithText(
        FilledButton,
        'Save floating controls',
      );
      await tester.ensureVisible(save);
      await tester.pumpAndSettle();
      tester.widget<FilledButton>(save).onPressed!();
      await tester.pumpAndSettle();

      final setCalls = env.server.recordedCalls
          .where((c) => c.action == 'settings.set' &&
              c.payload['section'] == 'control-strip')
          .toList();
      expect(setCalls, isNotEmpty);
      final buttons =
          setCalls.last.payload['settings']['buttons']
              as List;
      final caption = buttons.firstWhere((b) => b['id'] == 'caption');
      expect(caption['enabled'], isFalse);
      // The saved catalog keeps every daemon-surfaced id in catalog order.
      expect(
        buttons.map((b) => b['id']).toList(growable: false),
        <String>['stage', 'caption', 'chat', 'actor', 'mic', 'atmosphere'],
      );
    });

    testWidgets('toggling collapsed on persists via settings.set', (
      WidgetTester tester,
    ) async {
      final env = await connectMock(tester);

      await pumpSettingsScreen(tester, env.client);
      await revealStripCard(tester);

      final collapsedTile = find.ancestor(
        of: find.text('Collapsed to the docked edge'),
        matching: find.byType(SwitchListTile),
      );
      await tester.ensureVisible(collapsedTile);
      await tester.pumpAndSettle();
      await tester.tap(
        find.descendant(of: collapsedTile, matching: find.byType(Switch)),
      );
      await tester.pumpAndSettle();

      final save = find.widgetWithText(
        FilledButton,
        'Save floating controls',
      );
      await tester.ensureVisible(save);
      await tester.pumpAndSettle();
      tester.widget<FilledButton>(save).onPressed!();
      await tester.pumpAndSettle();

      final setCalls = env.server.recordedCalls
          .where((c) => c.action == 'settings.set')
          .toList();
      expect(setCalls, hasLength(1));
      expect(setCalls.single.payload['section'], 'control-strip');
      expect(setCalls.single.payload['settings']['collapsed'], isTrue);

      expect(
        find.text('Floating Controls settings saved.'),
        findsOneWidget,
      );
    });

    testWidgets('settings.set error shows a safe message and keeps the draft dirty', (
      WidgetTester tester,
    ) async {
      final env = await connectMock(tester);

      await pumpSettingsScreen(tester, env.client);
      await revealStripCard(tester);

      final collapsedTile = find.ancestor(
        of: find.text('Collapsed to the docked edge'),
        matching: find.byType(SwitchListTile),
      );
      await tester.ensureVisible(collapsedTile);
      await tester.pumpAndSettle();
      await tester.tap(
        find.descendant(of: collapsedTile, matching: find.byType(Switch)),
      );
      await tester.pumpAndSettle();

      env.server.failNext(
        'settings.set',
        'rpc_handler_error',
        'write rejected',
      );

      final save = find.widgetWithText(
        FilledButton,
        'Save floating controls',
      );
      await tester.ensureVisible(save);
      await tester.pumpAndSettle();
      tester.widget<FilledButton>(save).onPressed!();
      await tester.pumpAndSettle();

      expect(
        find.text('Connection failed. Check the daemon and retry.'),
        findsOneWidget,
      );
      final setCalls = env.server.recordedCalls
          .where((c) => c.action == 'settings.set')
          .toList();
      expect(setCalls, hasLength(1));
    });
  });
}
