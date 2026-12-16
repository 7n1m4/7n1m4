// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for the card editor wizard/form on
// CardsScreen (raw JSON vs typed fields, `extensions.airi` edits, save vs
// draft, outfit toggles) wired to MockDaemonServer. Drives the production
// DaemonClient wrappers so the tests fail if a payload shape or UI transition
// drifts.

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
    final target = scrollable ?? _verticalScrollable();
    if (target.evaluate().isNotEmpty) {
      await tester.scrollUntilVisible(
        finder,
        scrollDelta,
        scrollable: target,
      );
    }
  }
  await Scrollable.ensureVisible(
    tester.element(finder),
    alignment: 0.5,
  );
  await tester.pump();
  await tester.tap(finder);
  await tester.pumpAndSettle();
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
    final target = scrollable ?? _verticalScrollable();
    if (target.evaluate().isNotEmpty) {
      await tester.scrollUntilVisible(
        finder,
        scrollDelta,
        scrollable: target,
      );
    }
  }
  await Scrollable.ensureVisible(
    tester.element(finder),
    alignment: 0.5,
  );
  await tester.pump();
  await tester.enterText(finder, text);
  await tester.pumpAndSettle();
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

/// The current text of a text field's controller.
String? _textOf(WidgetTester tester, Finder finder) =>
    tester.widget<TextField>(finder).controller?.text;

/// A typed field inside the open detail card for [cardId].
Finder _detailField(String label, {required String cardId}) =>
    find.descendant(
      of: find.byKey(ValueKey<String>('card-detail-$cardId')),
      matching: find.widgetWithText(TextField, label),
    );

/// The Save button inside the open detail card for [cardId].
Finder _detailSaveButton({required String cardId}) =>
    find.descendant(
      of: find.byKey(ValueKey<String>('card-detail-$cardId')),
      matching: find.widgetWithText(FilledButton, 'Save'),
    );

/// An outfit row in the open detail card.
Finder _outfitRow(String id) => find.byKey(ValueKey<String>('outfit-$id'));

String _createCardId(CardWriteResult? result) => result!.id;

void main() {
  group('Card editor wizard flow', () {
    testWidgets(
      'raw JSON document populates typed fields on open',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        final id = _createCardId(await tester.runAsync(
          () => client.cardsCreate(
            name: 'Seed One',
            document: <String, dynamic>{
              'spec': 'chara_card_v3',
              'name': 'Seed One',
              'data': <String, dynamic>{
                'name': 'Seed One',
                'description': 'A seeded description',
                'systemPrompt': 'You are a helpful assistant.',
                'personality': 'cheerful',
                'scenario': 'a coffee shop',
                'first_mes': 'Hello there!',
                'extensions': <String, dynamic>{
                  'airi': <String, dynamic>{
                    'generation': <String, dynamic>{
                      'known': <String, dynamic>{
                        'maxTokens': 256,
                        'temperature': 0.9,
                        'topP': 0.95,
                        'contextWidth': 4096,
                      },
                      'compaction': <String, dynamic>{
                        'strategy': 'winnow',
                      },
                    },
                  },
                },
              },
            },
          ),
        ));

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client, initialCardId: id),
          ),
        );
        await _pumpMicrotasks(tester, steps: 12);

        final detailById = find.byKey(ValueKey<String>('card-detail-$id'));
        expect(detailById, findsOneWidget);

        // Identity / greeting fields read from `data`.
        expect(_textOf(tester, _detailField('description', cardId: id)),
            'A seeded description');
        expect(
          _textOf(tester, _detailField('systemPrompt', cardId: id)),
          'You are a helpful assistant.',
        );
        expect(_textOf(tester, _detailField('personality', cardId: id)),
            'cheerful');
        expect(_textOf(tester, _detailField('scenario', cardId: id)),
            'a coffee shop');
        expect(_textOf(tester, _detailField('greetings', cardId: id)),
            'Hello there!');

        // Generation fields read from `extensions.airi.generation.known`.
        expect(_textOf(tester, _detailField('maxTokens', cardId: id)), '256');
        expect(_textOf(tester, _detailField('temperature', cardId: id)),
            '0.9');
        expect(_textOf(tester, _detailField('topP', cardId: id)), '0.95');
        expect(
          _textOf(tester, _detailField('contextWidth', cardId: id)),
          '4096',
        );
        expect(
          _textOf(tester, _detailField('compactionStrategy', cardId: id)),
          'winnow',
        );

        expect(
          server.recordedCalls.any((c) => c.action == 'cards.get'),
          isTrue,
          reason: 'opening the card fetches it via cards.get',
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'typed field edits applied on Save write cards.update payload',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        final id = _createCardId(await tester.runAsync(
          () => client.cardsCreate(
            name: 'Seed One',
            document: <String, dynamic>{
              'spec': 'chara_card_v3',
              'name': 'Seed One',
              'data': <String, dynamic>{
                'name': 'Seed One',
                'description': 'A seeded description',
              },
            },
          ),
        ));

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client, initialCardId: id),
          ),
        );
        await _pumpMicrotasks(tester, steps: 12);

        final detailById = find.byKey(ValueKey<String>('card-detail-$id'));
        expect(detailById, findsOneWidget);

        await _enterVisibleText(
          tester,
          _detailField('description', cardId: id),
          'Updated celestial companion',
        );
        await _tapVisible(tester, _detailSaveButton(cardId: id));
        await _pumpMicrotasks(tester, steps: 12);

        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'cards.update' &&
                c.payload['id'] == id &&
                c.payload['document']['data']['description'] ==
                    'Updated celestial companion' &&
                c.payload['name'] == 'Seed One',
          ),
          isTrue,
        );
        final persisted = await tester.runAsync(() => client.cardsGet(id));
        expect(persisted!['data']['description'], 'Updated celestial companion');

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'generation fields write extensions.airi.generation on Save',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        final id = _createCardId(await tester.runAsync(
          () => client.cardsCreate(
            name: 'Seed One',
            document: <String, dynamic>{
              'spec': 'chara_card_v3',
              'name': 'Seed One',
              'data': <String, dynamic>{
                'name': 'Seed One',
                'extensions': <String, dynamic>{
                  'airi': <String, dynamic>{
                    'generation': <String, dynamic>{
                      'known': <String, dynamic>{
                        'maxTokens': 256,
                        'temperature': 0.9,
                      },
                    },
                  },
                },
              },
            },
          ),
        ));

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client, initialCardId: id),
          ),
        );
        await _pumpMicrotasks(tester, steps: 12);

        final detailById = find.byKey(ValueKey<String>('card-detail-$id'));
        expect(detailById, findsOneWidget);

        await _enterVisibleText(
          tester,
          _detailField('maxTokens', cardId: id),
          '512',
        );
        await _enterVisibleText(
          tester,
          _detailField('temperature', cardId: id),
          '0.5',
        );
        await _enterVisibleText(
          tester,
          _detailField('compactionStrategy', cardId: id),
          'prune',
        );
        await _tapVisible(tester, _detailSaveButton(cardId: id));
        await _pumpMicrotasks(tester, steps: 12);

        final updateCall = server.recordedCalls.firstWhere(
          (c) => c.action == 'cards.update' && c.payload['id'] == id,
        );
        final known =
            updateCall.payload['document']['data']['extensions']['airi']
                ['generation']['known'] as Map<String, dynamic>;
        expect(known['maxTokens'], 512);
        expect(known['temperature'], 0.5);
        final compaction =
            updateCall.payload['document']['data']['extensions']['airi']
                ['generation']['compaction'] as Map<String, dynamic>;
        expect(compaction['strategy'], 'prune');

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'outfit toggle writes cards.outfits.set and reports selection',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        final id = _createCardId(await tester.runAsync(
          () => client.cardsCreate(
            name: 'Outfit Card',
            document: <String, dynamic>{
              'spec': 'chara_card_v3',
              'name': 'Outfit Card',
              'data': <String, dynamic>{
                'name': 'Outfit Card',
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
          ),
        ));

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client, initialCardId: id),
          ),
        );
        await _pumpMicrotasks(tester, steps: 12);

        final detailById = find.byKey(ValueKey<String>('card-detail-$id'));
        expect(detailById, findsOneWidget);

        await _tapVisible(tester, _outfitRow('formal'));
        await _pumpMicrotasks(tester, steps: 10);

        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'cards.outfits.set' &&
                c.payload['id'] == id &&
                (c.payload['outfits'] as List)
                    .any((o) =>
                        o['id'] == 'formal' && o['defaultEnabled'] == true) &&
                (c.payload['outfits'] as List)
                    .any((o) =>
                        o['id'] == 'casual' && o['defaultEnabled'] == false),
          ),
          isTrue,
        );
        // Verify the selection flags were persisted on the document.
        final afterOutfit = await tester.runAsync(() => client.cardsGet(id));
        final persistedOutfits =
            afterOutfit!['data']['extensions']['airi']['outfits']
                as List<dynamic>;
        expect(
            persistedOutfits.any((o) =>
                o['id'] == 'formal' && o['defaultEnabled'] == true),
            isTrue);
        expect(
            persistedOutfits.any((o) =>
                o['id'] == 'casual' && o['defaultEnabled'] == false),
            isTrue);

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'save vs draft: edits are not persisted until Save',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        final id = _createCardId(await tester.runAsync(
          () => client.cardsCreate(
            name: 'Seed One',
            document: <String, dynamic>{
              'spec': 'chara_card_v3',
              'name': 'Seed One',
              'data': <String, dynamic>{
                'name': 'Seed One',
                'description': 'A seeded description',
              },
            },
          ),
        ));

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client, initialCardId: id),
          ),
        );
        await _pumpMicrotasks(tester, steps: 12);

        final detailById = find.byKey(ValueKey<String>('card-detail-$id'));
        expect(detailById, findsOneWidget);

        // Edit but do not save: nothing reaches cards.update.
        await _enterVisibleText(
          tester,
          _detailField('description', cardId: id),
          'Unsaved draft description',
        );
        await _pumpMicrotasks(tester, steps: 6);
        expect(
          server.recordedCalls.where((c) => c.action == 'cards.update'),
          isEmpty,
          reason: 'draft edits are not persisted',
        );
        final untouched = await tester.runAsync(() => client.cardsGet(id));
        expect(untouched!['data']['description'], 'A seeded description');

        // Now save: the draft is applied and persisted.
        await _tapVisible(tester, _detailSaveButton(cardId: id));
        await _pumpMicrotasks(tester, steps: 12);

        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'cards.update' &&
                c.payload['id'] == id &&
                c.payload['document']['data']['description'] ==
                    'Unsaved draft description',
          ),
          isTrue,
        );
        final persisted = await tester.runAsync(() => client.cardsGet(id));
        expect(persisted!['data']['description'], 'Unsaved draft description');

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'create card from typed fields via the new-card form',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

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
          'data': <String, dynamic>{
            'name': 'Nova Create',
            'description': 'Freshly created companion',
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
        await _tapVisible(tester, find.widgetWithText(FilledButton, 'Create'));
        await _pumpMicrotasks(tester, steps: 12);

        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'cards.create' &&
                c.payload['name'] == 'Nova Create' &&
                c.payload['document']['data']['name'] == 'Nova Create',
          ),
          isTrue,
        );

        final created = await tester.runAsync(client.cardsList);
        expect(created, hasLength(1));
        expect(created!.single['name'], 'Nova Create');
        final novaId = created.single['id'] as String;
        expect(
          find.byKey(ValueKey<String>('card-detail-$novaId')),
          findsOneWidget,
          reason: 'create opens the new card detail',
        );

        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'save failure surfaces the error and keeps state, then recovers',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1400, 1200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        final id = _createCardId(await tester.runAsync(
          () => client.cardsCreate(
            name: 'Seed One',
            document: <String, dynamic>{
              'spec': 'chara_card_v3',
              'name': 'Seed One',
              'data': <String, dynamic>{
                'name': 'Seed One',
                'description': 'A seeded description',
              },
            },
          ),
        ));

        await tester.pumpWidget(
          MaterialApp(
            localizationsDelegates: AppLocalizations.localizationsDelegates,
            supportedLocales: AppLocalizations.supportedLocales,
            home: CardsScreen(client: client, initialCardId: id),
          ),
        );
        await _pumpMicrotasks(tester, steps: 12);

        final detailById = find.byKey(ValueKey<String>('card-detail-$id'));
        expect(detailById, findsOneWidget);

        server.failNext('cards.update', 'rpc_handler_error', 'update failed');
        await _enterVisibleText(
          tester,
          _detailField('description', cardId: id),
          'New desc',
        );
        await _tapVisible(tester, _detailSaveButton(cardId: id));
        await _pumpMicrotasks(tester, steps: 12);

        expect(
          server.recordedCalls.any(
            (c) => c.action == 'cards.update' && c.payload['id'] == id,
          ),
          isTrue,
          reason: 'failed save still reached the daemon',
        );
        final untouched = await tester.runAsync(() => client.cardsGet(id));
        expect(untouched!['data']['description'], 'A seeded description');

        // Recover: save again with no failure pending.
        await _tapVisible(tester, _detailSaveButton(cardId: id));
        await _pumpMicrotasks(tester, steps: 12);

        final persisted = await tester.runAsync(() => client.cardsGet(id));
        expect(persisted!['data']['description'], 'New desc');

        expect(tester.takeException(), isNull);
      },
    );
  });
}
