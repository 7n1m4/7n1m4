// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for the Settings screen's catalog
// search and section persistence, wired to MockDaemonServer.
//
// Covers: section card rendering, visible/hidden catalog tiles, search
// filtering by title and keyword, empty-query suggestions, no-match state,
// and partial `settings.set` persistence (general section language).

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/settings/settings_screen.dart';

import '../support/mock_daemon_server.dart';

Future<({DaemonClient client, MockDaemonServer server})> _connectMock(
  WidgetTester tester, {
  bool allowActions = true,
}) async {
  final pair = await tester.runAsync(
    () => createConnectedMockClient(allowActions: allowActions),
  );
  addTearDown(() async {
    pair!.client.dispose();
  });
  return pair!;
}

Future<void> _settle(WidgetTester tester, {int steps = 8}) async {
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 10)));
  for (var i = 0; i < steps; i++) {
    await tester.pump(const Duration(milliseconds: 20));
  }
}

void main() {
  group('SettingsScreen catalog/search (MockDaemonServer)', () {
    testWidgets(
      'renders section cards and visible catalog area tiles',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;

        await tester.pumpWidget(
          MaterialApp(
            home: Material(
              child: SettingsScreen(client: client, onOpenConnections: () {}),
            ),
          ),
        );
        await _settle(tester);

        // Section cards (unique labels).
        expect(find.text('General Preferences'), findsOneWidget);
        expect(find.text('Theme'), findsOneWidget);
        expect(find.text('Save general'), findsOneWidget);
        expect(find.text('Save theme'), findsOneWidget);
        expect(find.text('Save captions'), findsOneWidget);

        // Visible hub area tiles (unique labels).
        expect(find.text('AIRI Card Editor'), findsOneWidget);
        expect(find.text('Companion Avatars'), findsOneWidget);
        expect(find.text('Memory Systems'), findsOneWidget);
        expect(find.text('Inference Providers'), findsOneWidget);
        expect(find.text('Sessions'), findsOneWidget);
        expect(find.text('Data Management'), findsOneWidget);
        expect(find.text('System Preferences'), findsOneWidget);
        expect(find.text('Floating Controls'), findsOneWidget);

        // Hidden areas are not rendered.
        expect(find.text('Stage Backgrounds'), findsNothing);
        expect(find.text('Documentation'), findsNothing);
        expect(find.text('About AIRI'), findsNothing);

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'search filters catalog results by title',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;

        await tester.pumpWidget(
          MaterialApp(
            home: Material(
              child: SettingsScreen(client: client, onOpenConnections: () {}),
            ),
          ),
        );
        await _settle(tester);

        await tester.enterText(find.byKey(const Key('settings-search-field')), 'memory');
        await _settle(tester);

        // Search result ListTile carries a stable per-item key.
        expect(find.byKey(const ValueKey('settings-search-result-area-memory')), findsOneWidget);
        // 'Data Management' (id: area-data) does not match 'memory'.
        expect(find.byKey(const ValueKey('settings-search-result-area-data')), findsNothing);

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'search matches keywords across catalog nodes',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;

        await tester.pumpWidget(
          MaterialApp(
            home: Material(
              child: SettingsScreen(client: client, onOpenConnections: () {}),
            ),
          ),
        );
        await _settle(tester);

        await tester.enterText(find.byKey(const Key('settings-search-field')), 'sticker');
        await _settle(tester);

        expect(find.byKey(const ValueKey('settings-search-result-card-stickers')), findsOneWidget);
        // 'Sessions' does not match 'sticker' in title/category/keywords.
        expect(find.byKey(const ValueKey('settings-search-result-area-sessions')), findsNothing);

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'empty query shows bounded suggestions',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;

        await tester.pumpWidget(
          MaterialApp(
            home: Material(
              child: SettingsScreen(client: client, onOpenConnections: () {}),
            ),
          ),
        );
        await _settle(tester);

        await tester.tap(find.byKey(const Key('settings-search-field')));
        await _settle(tester);

        expect(find.text('Search Results'), findsOneWidget);
        expect(find.text('No results'), findsNothing);

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'no-match query shows No results',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;

        await tester.pumpWidget(
          MaterialApp(
            home: Material(
              child: SettingsScreen(client: client, onOpenConnections: () {}),
            ),
          ),
        );
        await _settle(tester);

        await tester.enterText(
          find.byKey(const Key('settings-search-field')),
          'zzz-no-match',
        );
        await _settle(tester);

        expect(find.text('No results'), findsOneWidget);

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'editing general language and saving calls settings.set with the section',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        await tester.pumpWidget(
          MaterialApp(
            home: Material(
              child: SettingsScreen(client: client, onOpenConnections: () {}),
            ),
          ),
        );
        await _settle(tester);

        await tester.enterText(
          find.byWidgetPredicate(
            (widget) =>
                widget is TextField && widget.decoration?.labelText == 'Language code',
          ),
          'de',
        );
        await _settle(tester);

        await tester.tap(find.text('Save general').first);
        await _settle(tester);

        expect(
          server.recordedCalls.any(
            (call) =>
                call.action == 'settings.set' &&
                call.payload['section'] == 'general' &&
                call.payload['settings']['language'] == 'de',
          ),
          isTrue,
        );
        expect(find.text('General Preferences settings saved.'), findsOneWidget);

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'save persists the merged section language across saves',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        await tester.pumpWidget(
          MaterialApp(
            home: Material(
              child: SettingsScreen(client: client, onOpenConnections: () {}),
            ),
          ),
        );
        await _settle(tester);

        await tester.enterText(
          find.byWidgetPredicate(
            (widget) =>
                widget is TextField && widget.decoration?.labelText == 'Language code',
          ),
          'fr',
        );
        await _settle(tester);

        await tester.tap(find.text('Save general').first);
        await _settle(tester);

        expect(
          server.recordedCalls.where(
            (call) => call.action == 'settings.set' && call.payload['section'] == 'general',
          ).length,
          greaterThanOrEqualTo(1),
        );
        expect(
          server.recordedCalls.lastWhere(
            (call) => call.action == 'settings.set' && call.payload['section'] == 'general',
          ).payload['settings']['language'],
          'fr',
        );

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'clearing the search returns to empty suggestions',
      (WidgetTester tester) async {
        final pair = await _connectMock(tester);
        final client = pair.client;

        await tester.pumpWidget(
          MaterialApp(
            home: Material(
              child: SettingsScreen(client: client, onOpenConnections: () {}),
            ),
          ),
        );
        await _settle(tester);

        await tester.enterText(find.byKey(const Key('settings-search-field')), 'memory');
        await _settle(tester);
        expect(find.byKey(const ValueKey('settings-search-result-area-memory')), findsOneWidget);

        await tester.enterText(find.byKey(const Key('settings-search-field')), '');
        await _settle(tester);
        expect(find.text('Search Results'), findsOneWidget);
        expect(find.text('No results'), findsNothing);

        expect(tester.takeException(), isNull);
      },
    );
  });
}
