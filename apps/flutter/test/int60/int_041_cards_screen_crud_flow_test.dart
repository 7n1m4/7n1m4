// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for CardsScreen wired to
// MockDaemonServer, covering list, detail/open, create, update, like/bookmark,
// active selection, delete, and empty/error states.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/cards/cards_screen.dart';
import 'package:anima_control/l10n/app_localizations.dart';

import '../support/mock_daemon_server.dart';

Future<void> _pumpMicrotasks(
  WidgetTester tester, {
  int steps = 6,
  Duration step = const Duration(milliseconds: 20),
}) async {
  await tester.runAsync(
    () => Future<void>.delayed(const Duration(milliseconds: 10)),
  );
  for (var i = 0; i < steps; i++) {
    await tester.pump(step);
  }
}

Finder _verticalScrollable({Finder? within}) {
  final predicate = find.byWidgetPredicate(
    (widget) =>
        widget is Scrollable && widget.axisDirection == AxisDirection.down,
  );
  if (within != null) {
    return find.descendant(of: within, matching: predicate).first;
  }
  return predicate.last;
}

Future<void> _tapVisible(
  WidgetTester tester,
  Finder finder, {
  double scrollDelta = 300,
  Finder? scrollable,
}) async {
  if (finder.evaluate().isEmpty) {
    final targetScrollable = scrollable ?? _verticalScrollable();
    if (targetScrollable.evaluate().isNotEmpty) {
      await tester.scrollUntilVisible(
        finder,
        scrollDelta,
        scrollable: targetScrollable,
      );
    }
  }
  await Scrollable.ensureVisible(
    tester.element(finder),
    alignment: 0.5,
  );
  await tester.pump();
  await tester.tap(finder);
  await _pumpMicrotasks(tester);
}

Future<void> _enterVisibleText(
  WidgetTester tester,
  Finder finder,
  String text, {
  double scrollDelta = 300,
  Finder? scrollable,
}) async {
  if (finder.evaluate().isEmpty) {
    final targetScrollable = scrollable ?? _verticalScrollable();
    if (targetScrollable.evaluate().isNotEmpty) {
      await tester.scrollUntilVisible(
        finder,
        scrollDelta,
        scrollable: targetScrollable,
      );
    }
  }
  await Scrollable.ensureVisible(
    tester.element(finder),
    alignment: 0.5,
  );
  await tester.pump();
  await tester.enterText(finder, text);
  await _pumpMicrotasks(tester, steps: 3);
}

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

Future<void> _seedTwoCards(DaemonClient client) async {
  await client.cardsCreate(
    name: 'Neko Alpha',
    document: <String, dynamic>{
      'spec': 'chara_card_v3',
      'data': <String, dynamic>{
        'name': 'Neko Alpha',
        'description': 'Initial companion',
      },
    },
  );
  await client.cardsCreate(
    name: 'Luna Import',
    document: <String, dynamic>{
      'spec': 'chara_card_v3',
      'data': <String, dynamic>{
        'name': 'Luna Import',
        'description': 'Moonlit companion',
      },
    },
  );
}

void main() {
  group('CardsScreen CRUD flow', () {
    testWidgets(
      'shows empty state initially and lists cards after reload',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final pair = await _connectMock(tester);
        final client = pair.client;

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client),
          ),
        );
        await _pumpMicrotasks(tester, steps: 8);

        expect(find.text('No cards available'), findsOneWidget);
        expect(find.byType(CardsScreen), findsOneWidget);

        await _seedTwoCards(client);
        await _tapVisible(tester, find.byIcon(Icons.refresh));
        await _pumpMicrotasks(tester, steps: 10);

        expect(find.text('Neko Alpha'), findsOneWidget);
        expect(find.text('Luna Import'), findsOneWidget);
        expect(find.text('No cards available'), findsNothing);
        await tester.runAsync(() async { client.dispose(); });
      },
    );

    testWidgets(
      'opens a card detail view and updates typed fields',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        await _seedTwoCards(client);
        await tester.runAsync(() async {
          await client.cardsList();
        });

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client),
          ),
        );
        await _pumpMicrotasks(tester, steps: 8);

        await _tapVisible(tester, find.text('Neko Alpha'));
        await _pumpMicrotasks(tester, steps: 10);

        final nekoCards = await tester.runAsync(() => client.cardsList());
        final nekoId = nekoCards!.firstWhere(
          (c) => c['name'] == 'Neko Alpha',
        )['id'] as String;
        final detailById = find.byKey(ValueKey<String>('card-detail-$nekoId'));
        expect(detailById, findsOneWidget);

        await _enterVisibleText(
          tester,
          find.descendant(
            of: detailById,
            matching: find.widgetWithText(TextField, 'Name'),
          ),
          'Neko Alpha',
        );
        await _enterVisibleText(
          tester,
          find.descendant(
            of: detailById,
            matching: find.widgetWithText(TextField, 'description'),
          ),
          'Updated celestial companion',
        );
        await _tapVisible(
          tester,
          find.descendant(
            of: detailById,
            matching: find.widgetWithText(FilledButton, 'Save'),
          ),
        );
        await _pumpMicrotasks(tester, steps: 10);

        expect(
          server.recordedCalls.any(
            (c) => c.action == 'cards.update' && c.payload['id'] == nekoId,
          ),
          isTrue,
        );
        final updatedDoc = await tester.runAsync(() => client.cardsGet(nekoId));
        final updatedData = updatedDoc!['data'] as Map<String, dynamic>;
        expect(updatedData['description'], 'Updated celestial companion');
        await tester.runAsync(() async { client.dispose(); });
      },
    );

    testWidgets(
      'toggles liked and bookmarked metadata on an opened card',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final pair = await _connectMock(tester);
        final client = pair.client;

        await _seedTwoCards(client);
        await tester.runAsync(() async {
          await client.cardsList();
        });

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client),
          ),
        );
        await _pumpMicrotasks(tester, steps: 8);

        await _tapVisible(tester, find.text('Neko Alpha'));
        await _pumpMicrotasks(tester, steps: 10);

        final nekoCards = await tester.runAsync(() => client.cardsList());
        final nekoId = nekoCards!.firstWhere(
          (c) => c['name'] == 'Neko Alpha',
        )['id'] as String;
        final detailById = find.byKey(ValueKey<String>('card-detail-$nekoId'));

        await _tapVisible(
          tester,
          find.descendant(
            of: detailById,
            matching: find.text('Liked'),
          ),
        );
        await _pumpMicrotasks(tester, steps: 6);
        final meta = await tester.runAsync(() => client.cardsMetadata(nekoId));
        expect(meta!.liked, isTrue);
        expect(meta.bookmarked, isFalse);

        await _tapVisible(
          tester,
          find.descendant(
            of: detailById,
            matching: find.text('Bookmarked'),
          ),
        );
        await _pumpMicrotasks(tester, steps: 6);
        final meta2 = await tester.runAsync(() => client.cardsMetadata(nekoId));
        expect(meta2!.liked, isTrue);
        expect(meta2.bookmarked, isTrue);
        await tester.runAsync(() async { client.dispose(); });
      },
    );

    testWidgets(
      'deletes a card via its row delete icon',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        await _seedTwoCards(client);
        await tester.runAsync(() async {
          await client.cardsList();
        });

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client),
          ),
        );
        await _pumpMicrotasks(tester, steps: 8);

        final nekoCards = await tester.runAsync(() => client.cardsList());
        final nekoId = nekoCards!.firstWhere(
          (c) => c['name'] == 'Neko Alpha',
        )['id'] as String;

        final cardsScrollableState = tester.state<ScrollableState>(
          _verticalScrollable(within: find.byType(CardsScreen)),
        );
        cardsScrollableState.position.jumpTo(0);
        await _pumpMicrotasks(tester);
        await _tapVisible(tester, find.byIcon(Icons.delete).first);
        await _tapVisible(tester, find.widgetWithText(FilledButton, 'Delete'));
        await _pumpMicrotasks(tester, steps: 10);

        expect(
          server.recordedCalls.any(
            (c) => c.action == 'cards.delete' && c.payload['id'] == nekoId,
          ),
          isTrue,
        );
        final remaining = await tester.runAsync(() => client.cardsList());
        expect(remaining!.any((c) => c['id'] == nekoId), isFalse);
        await tester.runAsync(() async { client.dispose(); });
      },
    );

    testWidgets(
      'surfaces error when cards.list fails and recovers on refresh',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client),
          ),
        );
        await _pumpMicrotasks(tester, steps: 8);

        server.failNext('cards.list', 'rpc_handler_error', 'list failed');
        await _tapVisible(tester, find.byIcon(Icons.refresh));
        await _pumpMicrotasks(tester, steps: 10);
        expect(find.text('list failed'), findsOneWidget);

        await _tapVisible(tester, find.byIcon(Icons.refresh));
        await _pumpMicrotasks(tester, steps: 8);
        expect(find.text('list failed'), findsNothing);
        expect(find.text('No cards available'), findsOneWidget);
        await tester.runAsync(() async { client.dispose(); });
      },
    );

    testWidgets(
      'creates a card from the new-card form and imports a second via JSON',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client),
          ),
        );
        await _pumpMicrotasks(tester, steps: 8);

        expect(find.text('No cards available'), findsOneWidget);

        final cardDoc = <String, dynamic>{
          'spec': 'chara_card_v3',
          'name': 'Nova Create',
          'data': <String, dynamic>{
            'name': 'Nova Create',
            'description': 'Freshly created companion',
            'extensions': <String, dynamic>{
              'airi': <String, dynamic>{
                'outfits': <Map<String, dynamic>>[
                  <String, dynamic>{
                    'id': 'casual',
                    'name': 'Casual Wear',
                    'type': 'mesh',
                    'defaultEnabled': true,
                  },
                ],
              },
            },
          },
        };

        await _enterVisibleText(
          tester,
          find.widgetWithText(TextField, 'Name').first,
          'Nova Create',
        );
        await _enterVisibleText(
          tester,
          find.widgetWithText(TextField, 'Card JSON document').first,
          jsonEncode(cardDoc),
        );
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Create'),
        );
        await _pumpMicrotasks(tester, steps: 10);

        final created = await tester.runAsync(client.cardsList);
        expect(created, hasLength(1));
        final novaId = created!.single['id'] as String;
        expect(created.single['name'], 'Nova Create');

        final detailById = find.byKey(ValueKey<String>('card-detail-$novaId'));
        expect(detailById, findsOneWidget);

        final importPayload = jsonEncode(<String, dynamic>{
          'spec': 'chara_card_v3',
          'data': <String, dynamic>{
            'name': 'Luna Import',
            'description': 'Imported moonlit companion',
          },
        });
        await _enterVisibleText(
          tester,
          find.widgetWithText(TextField, 'Card JSON (object or envelope)'),
          importPayload,
          scrollDelta: -300,
        );
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Import'),
          scrollDelta: -300,
        );
        await _pumpMicrotasks(tester, steps: 10);

        final allCards = await tester.runAsync(client.cardsList);
        expect(allCards, hasLength(2));
        expect(allCards!.any((c) => c['name'] == 'Luna Import'), isTrue);
        expect(find.text('Luna Import'), findsOneWidget);

        expect(
          server.recordedCalls.any((c) => c.action == 'cards.import'),
          isTrue,
        );
        await tester.runAsync(() async { client.dispose(); });
      },
    );

    testWidgets(
      'opens a card via initialCardId and selects an outfit',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final pair = await _connectMock(tester);
        final client = pair.client;
        final server = pair.server;

        final id = await tester.runAsync(() async {
          final result = await client.cardsCreate(
            name: 'Outfit Card',
            document: <String, dynamic>{
              'spec': 'chara_card_v3',
              'data': <String, dynamic>{
                'name': 'Outfit Card',
                'description': 'Outfit companion',
                'extensions': <String, dynamic>{
                  'airi': <String, dynamic>{
                    'outfits': <Map<String, dynamic>>[
                      <String, dynamic>{
                        'id': 'casual',
                        'name': 'Casual Wear',
                        'type': 'mesh',
                        'defaultEnabled': true,
                      },
                      <String, dynamic>{
                        'id': 'formal',
                        'name': 'Formal Gown',
                        'type': 'mesh',
                        'defaultEnabled': false,
                      },
                    ],
                  },
                },
              },
            },
          );
          return result.id;
        });

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(
              client: client,
              initialCardId: id,
            ),
          ),
        );
        await _pumpMicrotasks(tester, steps: 10);

        final detailFinder = find.byKey(ValueKey<String>('card-detail-$id'));
        expect(detailFinder, findsOneWidget);

        await _tapVisible(
          tester,
          find.byKey(const ValueKey<String>('outfit-formal')),
        );
        await _pumpMicrotasks(tester, steps: 8);

        expect(
          server.recordedCalls.any(
            (c) => c.action == 'cards.outfits.set' && c.payload['id'] == id,
          ),
          isTrue,
        );
        final cardsScrollableState = tester.state<ScrollableState>(
          _verticalScrollable(within: find.byType(CardsScreen)),
        );
        cardsScrollableState.position.jumpTo(0);
        await _pumpMicrotasks(tester);
        expect(find.text('Selected outfit "formal"'), findsOneWidget);
        await tester.runAsync(() async { client.dispose(); });
      },
    );
  });
}
