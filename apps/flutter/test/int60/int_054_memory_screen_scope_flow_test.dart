// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for MemoryScreen wired to
// MockDaemonServer. Covers character/universe scope switching, journal and
// echo chip search, entry deletion, stale-response suppression across rapid
// scope switches, and empty/unavailable states.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/memory/memory_screen.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';

import '../support/mock_daemon_server.dart';

Future<void> _pumpScreen(
  WidgetTester tester,
  DaemonClient client,
) async {
  tester.view.physicalSize = const Size(1280, 2600);
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.reset);

  await tester.pumpWidget(MaterialApp(home: MemoryScreen(client: client)));
  await tester.pumpAndSettle();
}

Future<void> _enterTextVisible(
  WidgetTester tester,
  Finder finder,
  String text,
) async {
  await tester.pumpAndSettle();
  await tester.enterText(finder, text);
  await tester.pump();
}

Future<void> _enterScope(
  WidgetTester tester,
  String character, {
  String? universe,
}) async {
  if (character.isNotEmpty) {
    await _enterTextVisible(
      tester,
      find.byKey(const Key('memory-character-scope')),
      character,
    );
  }
  if (universe != null && universe.isNotEmpty) {
    await _enterTextVisible(
      tester,
      find.byKey(const Key('memory-universe-scope')),
      universe,
    );
  }
  await tester.pump(const Duration(milliseconds: 350));
  await tester.pumpAndSettle();
}

void main() {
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

  group('MemoryScreen scope flow', () {
    testWidgets(
      'character scope switch triggers scoped stmm.list and displays summaries',
      (WidgetTester tester) async {
        final scopes = <String>[];
        server.overrideHandler('stmm.list', (action, p) {
          scopes.add((p['character_id'] ?? 'none').toString());
          return <String, dynamic>{
            'summaries': <Map<String, dynamic>>[
              <String, dynamic>{
                'id': 's1',
                'day': '2026-12-16',
                'content': 'Scoped summary for char-aria',
                'tokenEstimate': 12,
              },
            ],
          };
        });

        await _pumpScreen(tester, client);
        expect(scopes.last, 'none');

        await _enterScope(tester, 'char-aria');

        expect(scopes.last, 'char-aria');
        expect(find.text('Scoped summary for char-aria'), findsOneWidget);
        expect(find.text('day 2026-12-16'), findsOneWidget);
      },
    );

    testWidgets(
      'universe scope switch filters echo chips via echo.list',
      (WidgetTester tester) async {
        final universes = <String?>[];
        server.overrideHandler('echo.list', (action, p) {
          universes.add(
            (p['universe_id'] ?? p['universeId']) as String?,
          );
          return <String, dynamic>{
            'chips': <Map<String, dynamic>>[
              <String, dynamic>{
                'id': 'chip-1',
                'character_id': 'char-aria',
                'universe_id': 'univ-1',
                'chip_json': '{"content":"Loves stargazing","type":"mood"}',
              },
            ],
          };
        });

        await _pumpScreen(tester, client);

        await _enterScope(tester, 'char-aria', universe: 'univ-1');

        expect(universes.last, 'univ-1');
        final chipTile = find.widgetWithText(ListTile, 'Loves stargazing');
        expect(
          find.descendant(of: chipTile, matching: find.text('mood')),
          findsOneWidget,
        );
      },
    );

    testWidgets(
      'journal search narrows entries via journal.search',
      (WidgetTester tester) async {
        final queries = <String>[];
        server.overrideHandler('journal.search', (action, p) {
          queries.add((p['query'] ?? '').toString());
          final all = <Map<String, dynamic>>[
            <String, dynamic>{
              'id': 'j1',
              'kind': 'note',
              'content': 'Met Aria at the observatory',
            },
            <String, dynamic>{
              'id': 'j2',
              'kind': 'note',
              'content': 'Bought green tea at the market',
            },
          ];
          final q = (p['query'] ?? '').toString().toLowerCase();
          final filtered = q.isEmpty
              ? all
              : all.where((e) =>
                  (e['content'] as String).toLowerCase().contains(q)).toList();
          return <String, dynamic>{'entries': filtered, 'truncated': false};
        });

        await _pumpScreen(tester, client);

        await _enterTextVisible(
          tester,
          find.byKey(const Key('memory-search')),
          'observatory',
        );
        await tester.pump(const Duration(milliseconds: 350));
        await tester.pumpAndSettle();

        expect(queries.last, 'observatory');
        expect(find.text('Met Aria at the observatory'), findsOneWidget);
        expect(find.text('Bought green tea at the market'), findsNothing);
      },
    );

    testWidgets(
      'delete journal entry removes it from UI and daemon',
      (WidgetTester tester) async {
        await _pumpScreen(tester, client);

        await _enterTextVisible(
          tester,
          find.widgetWithText(TextField, 'New journal entry'),
          'Met Aria at the observatory',
        );
        await tester.tap(
          find.widgetWithText(FilledButton, 'Append journal entry'),
        );
        await tester.pumpAndSettle();

        expect(find.text('Met Aria at the observatory'), findsOneWidget);

        await tester.tap(find.byKey(const Key('memory-entry-delete')));
        await tester.pumpAndSettle();
        expect(find.text('Delete journal entry?'), findsOneWidget);
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();

        expect(find.text('Met Aria at the observatory'), findsNothing);
        expect(find.text('No journal entries'), findsOneWidget);
      },
    );

    testWidgets(
      'delete echo chip removes it from UI and daemon',
      (WidgetTester tester) async {
        await _pumpScreen(tester, client);

        await _enterScope(tester, 'char-aria');
        await _enterTextVisible(
          tester,
          find.byKey(const Key('memory-chip-text')),
          'Loves stargazing at midnight',
        );
        await tester.tap(find.byKey(const Key('memory-chip-add')));
        await tester.pumpAndSettle();

        expect(find.text('Loves stargazing at midnight'), findsOneWidget);

        await tester.tap(find.byKey(const Key('memory-chip-delete')));
        await tester.pumpAndSettle();
        expect(find.text('Delete echo chip?'), findsOneWidget);
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();

        expect(find.text('Loves stargazing at midnight'), findsNothing);
        expect(find.text('No echo chips'), findsOneWidget);
      },
    );

    testWidgets(
      'stale scope data is cleared on rapid scope switch',
      (WidgetTester tester) async {
        server.overrideHandler('stmm.list', (action, p) {
          final scope = (p['character_id'] ?? 'none').toString();
          return <String, dynamic>{
            'summaries': <Map<String, dynamic>>[
              <String, dynamic>{
                'id': 's_$scope',
                'day': '2026-12-16',
                'content': 'Summary for $scope',
                'tokenEstimate': 10,
              },
            ],
          };
        });

        await _pumpScreen(tester, client);

        await _enterScope(tester, 'alpha');
        expect(find.text('Summary for alpha'), findsOneWidget);

        await _enterScope(tester, 'beta');
        expect(find.text('Summary for beta'), findsOneWidget);
        expect(find.text('Summary for alpha'), findsNothing);
      },
    );

    testWidgets(
      'empty state shows placeholders when no data',
      (WidgetTester tester) async {
        await _pumpScreen(tester, client);

        expect(find.text('No summaries'), findsOneWidget);
        expect(find.text('No echo chips'), findsOneWidget);
        expect(find.text('No events'), findsOneWidget);
        expect(find.text('No journal entries'), findsOneWidget);
        expect(find.text('No retrieved memories'), findsOneWidget);
      },
    );

    testWidgets(
      'unavailable retrieval shows false and no retrieved memories',
      (WidgetTester tester) async {
        server.overrideHandler(
          'retrieval.status',
          (action, p) => <String, dynamic>{'available': false},
        );

        await _pumpScreen(tester, client);

        final retrievalTile = find.widgetWithText(
          ListTile,
          'Retrieval available',
        );
        expect(
          find.descendant(of: retrievalTile, matching: find.text('false')),
          findsOneWidget,
        );

        await _enterTextVisible(
          tester,
          find.byKey(const Key('memory-retrieval-search')),
          'stargazing',
        );
        await tester.tap(find.byKey(const Key('memory-retrieval-search-button')));
        await tester.pumpAndSettle();

        expect(find.text('No retrieved memories'), findsOneWidget);
        expect(find.text('Retrieval search complete'), findsOneWidget);
        expect(
          server.recordedCalls.any((c) => c.action == 'retrieval.search'),
          isTrue,
        );
      },
    );
  });
}
