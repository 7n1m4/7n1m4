// SPDX-License-Identifier: MIT
// nem200: deterministic edge-case unit tests for NavigationShell (navigation_shell.dart
// public API only: seven destinations/tabs, index bounds, rail-vs-bar layout, selection
// callbacks). No live daemon, no wire frames; a deterministic fake DaemonClient drives
// the shell.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/navigation/navigation_shell.dart';

import '../support/fakes.dart';

/// Deterministic double capturing the RPC surface NavigationShell consumes.
class _NavClient extends FakeChatClient {
  _NavClient() : super();

  int cardsListCalls = 0;
  int settingsGetCalls = 0;
  final List<String> settingsGetSections = <String>[];

  @override
  Future<ListPage<Map<String, dynamic>>> cardsListPage({
    int limit = 50,
    Object? cursor,
  }) async {
    cardsListCalls++;
    return const ListPage<Map<String, dynamic>>(
      items: <Map<String, dynamic>>[],
      truncated: false,
      nextCursor: null,
    );
  }

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    settingsGetCalls++;
    settingsGetSections.add(section);
    return <String, dynamic>{};
  }
}

Future<void> _pumpShell(
  WidgetTester tester,
  _NavClient client, {
  bool wide = false,
}) async {
  if (wide) {
    tester.view.physicalSize = const Size(1920, 1080);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
  }

  await tester.pumpWidget(
    MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: NavigationShell(client: client),
    ),
  );
  await tester.pump(const Duration(milliseconds: 10));
}

Future<void> _tapDestination(WidgetTester tester, String label) async {
  await tester.tap(
    find.descendant(
      of: find.byType(NavigationBar),
      matching: find.text(label),
    ),
  );
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 100));
  await tester.pump();
}

void main() {
  group('NavigationShell destinations and selection', () {
    test('settingsDestinationIndex points at Settings', () {
      expect(settingsDestinationIndex, 2);
    });

    testWidgets('opens on the first destination (index 0 = Control)', (
      tester,
    ) async {
      final client = _NavClient();
      addTearDown(client.dispose);

      await _pumpShell(tester, client);

      final bar = tester.widget<NavigationBar>(find.byType(NavigationBar));
      expect(bar.selectedIndex, 0);
      expect(find.text('Control'), findsOneWidget);
    });

    testWidgets('exposes exactly seven destinations in fixed order', (
      tester,
    ) async {
      final client = _NavClient();
      addTearDown(client.dispose);

      await _pumpShell(tester, client);

      final bar = tester.widget<NavigationBar>(find.byType(NavigationBar));
      expect(bar.destinations.length, 7);

      final labels = <String>[
        'Control',
        'Chat',
        'Settings',
        'Connections',
        'About',
        'Stage',
        'Speech',
      ];
      for (var i = 0; i < labels.length; i++) {
        expect(
          find.descendant(
            of: find.byType(NavigationBar),
            matching: find.text(labels[i]),
          ),
          findsOneWidget,
          reason: 'destination $i (${labels[i]}) must be present',
        );
      }
    });

    testWidgets('tapping each destination sets selectedIndex to its tab', (
      tester,
    ) async {
      final client = _NavClient();
      addTearDown(client.dispose);

      await _pumpShell(tester, client);

      final labels = <String>[
        'Control',
        'Chat',
        'Settings',
        'Connections',
        'About',
        'Stage',
        'Speech',
      ];
      for (var i = 0; i < labels.length; i++) {
        await _tapDestination(tester, labels[i]);
        final bar = tester.widget<NavigationBar>(find.byType(NavigationBar));
        expect(bar.selectedIndex, i,
            reason: 'tapping ${labels[i]} must select index $i');
      }
    });

    testWidgets('selection stays within index bounds (0..6) after every tap', (
      tester,
    ) async {
      final client = _NavClient();
      addTearDown(client.dispose);

      await _pumpShell(tester, client);

      // Tap every destination multiple times; index must never leave range.
      final labels = <String>[
        'Control',
        'Chat',
        'Settings',
        'Connections',
        'About',
        'Stage',
        'Speech',
      ];
      for (var round = 0; round < 3; round++) {
        for (var i = 0; i < labels.length; i++) {
          await _tapDestination(tester, labels[i]);
          final bar = tester.widget<NavigationBar>(find.byType(NavigationBar));
          expect(bar.selectedIndex, i);
          expect(bar.selectedIndex, greaterThanOrEqualTo(0));
          expect(bar.selectedIndex, lessThan(7));
        }
      }
    });

    testWidgets('selection callback updates index on repeated re-tap of same tab', (
      tester,
    ) async {
      final client = _NavClient();
      addTearDown(client.dispose);

      await _pumpShell(tester, client);

      await _tapDestination(tester, 'Chat');
      expect(
        tester.widget<NavigationBar>(find.byType(NavigationBar)).selectedIndex,
        1,
      );
      await _tapDestination(tester, 'Chat');
      expect(
        tester.widget<NavigationBar>(find.byType(NavigationBar)).selectedIndex,
        1,
      );
    });

    testWidgets('rail is deferred: wide viewport still renders NavigationBar', (
      tester,
    ) async {
      final client = _NavClient();
      addTearDown(client.dispose);

      await _pumpShell(tester, client, wide: true);

      expect(find.byType(NavigationBar), findsOneWidget);
    });

    testWidgets('Chat and Stage selection trigger card/caption loads', (
      tester,
    ) async {
      final client = _NavClient();
      addTearDown(client.dispose);

      await _pumpShell(tester, client);

      final cardsBefore = client.cardsListCalls;
      final settingsBefore = client.settingsGetCalls;

      await _tapDestination(tester, 'Chat');
      await tester.pump(const Duration(milliseconds: 200));

      expect(client.cardsListCalls, greaterThan(cardsBefore));
      expect(client.settingsGetCalls, greaterThan(settingsBefore));
      expect(client.settingsGetSections, contains('captions'));

      await _tapDestination(tester, 'Stage');
      await tester.pump(const Duration(milliseconds: 200));

      expect(client.cardsListCalls, greaterThan(cardsBefore + 1));
    });
  });
}
