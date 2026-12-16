// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for MemorySignalsScreen wired to
// MockDaemonServer through a real DaemonClient. Covers dreamState patch
// rendering, the enabled/threshold/max-sessions/strict-afk controls, save
// error handling, and status/refresh feedback.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/settings/memory_signals_screen.dart';

import '../support/mock_daemon_server.dart';

Future<String> _seedDreamCard({
  required DaemonClient client,
  bool enabled = true,
  String threshold = 'balanced',
  int maxSessions = 4,
  int timeoutMinutes = 60,
  int minTurns = 4,
  bool strictAfk = true,
}) async {
  final created = await client.cardsCreate(
    name: 'Dreamer',
    document: <String, dynamic>{
      'spec': 'chara_card_v3',
      'data': <String, dynamic>{'name': 'Dreamer'},
      'extensions': <String, dynamic>{
        'airi': <String, dynamic>{
          'dreamState': <String, dynamic>{
            'enabled': enabled,
            'journalingThreshold': threshold,
            'maxSessionsPerDay': maxSessions,
            'sessionTimeoutMinutes': timeoutMinutes,
            'minConversationTurns': minTurns,
            'strictAfkGating': strictAfk,
          },
        },
      },
    },
  );
  await client.settingsSet(
    'cards',
    <String, dynamic>{'activeCardId': created.id},
  );
  return created.id;
}

void main() {
  group('MemorySignalsScreen dream state', () {
    late DaemonClient client;
    late MockDaemonServer server;

    setUp(() async {
      final connected = await createConnectedMockClient();
      client = connected.client;
      server = connected.server;
    });

    tearDown(() {
      client.dispose();
      server.dispose();
    });

    Future<void> pumpScreen(WidgetTester tester) async {
      await tester.pumpWidget(
        MaterialApp(home: MemorySignalsScreen(client: client)),
      );
      await tester.pumpAndSettle();
    }

    testWidgets(
      'shows no-active-card state when cards section has no activeCardId',
      (WidgetTester tester) async {
        await pumpScreen(tester);

        expect(find.text('The Dream State'), findsOneWidget);
        expect(find.text('No active card selected.'), findsOneWidget);
        expect(find.byKey(const Key('dream-state-enabled')), findsNothing);
        expect(
          server.recordedCalls.any((c) => c.action == 'settings.get'),
          isTrue,
        );
      },
    );

    testWidgets(
      'renders dream state controls with loaded card values',
      (WidgetTester tester) async {
        await _seedDreamCard(client: client);
        await pumpScreen(tester);

        expect(find.text('The Dream State'), findsOneWidget);
        expect(find.byKey(const Key('dream-state-enabled')), findsOneWidget);
        expect(
          find.byKey(const ValueKey<String>('dream-journaling-threshold-balanced')),
          findsOneWidget,
        );
        expect(find.byKey(const Key('dream-max-sessions')), findsOneWidget);
        expect(find.byKey(const Key('dream-timeout')), findsOneWidget);
        expect(find.byKey(const Key('dream-min-turns')), findsOneWidget);
        expect(find.byKey(const Key('dream-strict-afk')), findsOneWidget);

        final enabledSwitch = tester.widget<SwitchListTile>(
          find.byKey(const Key('dream-state-enabled')),
        );
        expect(enabledSwitch.value, isTrue);

        final afkSwitch = tester.widget<SwitchListTile>(
          find.byKey(const Key('dream-strict-afk')),
        );
        expect(afkSwitch.value, isTrue);

        expect(
          server.recordedCalls.any((c) => c.action == 'cards.get'),
          isTrue,
        );
      },
    );

    testWidgets(
      'toggling enabled patches dreamState and shows status',
      (WidgetTester tester) async {
        await _seedDreamCard(client: client, enabled: true);
        await pumpScreen(tester);

        await tester.tap(find.byKey(const Key('dream-state-enabled')));
        await tester.pumpAndSettle();

        final updates = server.recordedCalls.where(
          (c) => c.action == 'cards.update',
        );
        expect(updates.isNotEmpty, isTrue);
        final doc = updates.last.payload['document'] as Map<String, dynamic>;
        final airi = doc['extensions'] as Map<String, dynamic>;
        final dreamState = airi['airi'] as Map<String, dynamic>;
        expect(dreamState['dreamState']['enabled'], isFalse);

        expect(find.byKey(const Key('dream-save-status')), findsOneWidget);
        expect(find.text('Dream state updated.'), findsOneWidget);
        expect(find.byKey(const Key('dream-save-error')), findsNothing);
      },
    );

    testWidgets(
      'changing journaling threshold patches dreamState',
      (WidgetTester tester) async {
        await _seedDreamCard(client: client, threshold: 'balanced');
        await pumpScreen(tester);

        await tester.tap(
          find.byKey(const ValueKey<String>('dream-journaling-threshold-balanced')),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.text('Lush — most sessions'));
        await tester.pumpAndSettle();

        final updates = server.recordedCalls.where(
          (c) => c.action == 'cards.update',
        );
        expect(updates.isNotEmpty, isTrue);
        final doc = updates.last.payload['document'] as Map<String, dynamic>;
        final airi = doc['extensions'] as Map<String, dynamic>;
        final dreamState = airi['airi'] as Map<String, dynamic>;
        expect(dreamState['dreamState']['journalingThreshold'], 'lush');

        expect(find.text('Dream state updated.'), findsOneWidget);
      },
    );

    testWidgets(
      'editing max sessions per day patches dreamState after debounce',
      (WidgetTester tester) async {
        await _seedDreamCard(client: client, maxSessions: 4);
        await pumpScreen(tester);

        await tester.enterText(
          find.byKey(const Key('dream-max-sessions')),
          '8',
        );
        await tester.pump(const Duration(milliseconds: 200));
        await tester.pumpAndSettle();

        final updates = server.recordedCalls.where(
          (c) => c.action == 'cards.update',
        );
        expect(updates.isNotEmpty, isTrue);
        final doc = updates.last.payload['document'] as Map<String, dynamic>;
        final airi = doc['extensions'] as Map<String, dynamic>;
        final dreamState = airi['airi'] as Map<String, dynamic>;
        expect(dreamState['dreamState']['maxSessionsPerDay'], 8);
      },
    );

    testWidgets(
      'toggling strict AFK gating patches dreamState',
      (WidgetTester tester) async {
        await _seedDreamCard(client: client, strictAfk: true);
        await pumpScreen(tester);

        await tester.tap(find.byKey(const Key('dream-strict-afk')));
        await tester.pumpAndSettle();

        final updates = server.recordedCalls.where(
          (c) => c.action == 'cards.update',
        );
        expect(updates.isNotEmpty, isTrue);
        final doc = updates.last.payload['document'] as Map<String, dynamic>;
        final airi = doc['extensions'] as Map<String, dynamic>;
        final dreamState = airi['airi'] as Map<String, dynamic>;
        expect(dreamState['dreamState']['strictAfkGating'], isFalse);
      },
    );

    testWidgets(
      'save error renders dream-save-error and a later save clears it',
      (WidgetTester tester) async {
        await _seedDreamCard(client: client, enabled: true);
        await pumpScreen(tester);

        server.failNext(
          'cards.update',
          'rpc_actions_disabled',
          'gateway actions are disabled',
        );
        await tester.tap(find.byKey(const Key('dream-state-enabled')));
        await tester.pumpAndSettle();

        expect(find.byKey(const Key('dream-save-error')), findsOneWidget);
        expect(
          find.textContaining('The daemon refused this action.'),
          findsOneWidget,
        );
        expect(find.byKey(const Key('dream-save-status')), findsNothing);

        // Failure is one-shot: the next save succeeds and clears the error.
        await tester.tap(find.byKey(const Key('dream-state-enabled')));
        await tester.pumpAndSettle();

        expect(find.byKey(const Key('dream-save-error')), findsNothing);
        expect(find.byKey(const Key('dream-save-status')), findsOneWidget);
        expect(find.text('Dream state updated.'), findsOneWidget);
      },
    );
  });
}
