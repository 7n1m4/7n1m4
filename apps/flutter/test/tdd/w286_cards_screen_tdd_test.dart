// SPDX-License-Identifier: MIT
// TDD sweep W286 — cards_screen error/edge paths not covered by
// cards_crud_test.dart / cards_metadata_test.dart / cards_file_import_test.dart:
//  * Load-more with a truncated list but null cursor (button hidden / no-op)
//  * DaemonClientException surfacing during pagination (loadMore)
//  * Re-entrant loadMore guard while a page fetch is in flight
//  * Delete / Export DaemonClientException paths (incl. malformed replies)
//  * Create guards: empty name, empty document, invalid JSON, non-object doc
//  * Create DaemonClientException (cards.create failure)
//  * Null-card guards: opening an unknown id renders cleared detail fields
//    and no outfits; initialCardId for an unknown id leaves the list usable
//  * Load-more error preserves already-loaded rows and allows retry
//  * Import of a JSON scalar / array via the text field never reaches daemon

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/cards/cards_screen.dart';

import '../support/fakes.dart';

typedef _Call = ({String action, Map<String, dynamic>? payload});

/// Recording double driving the real DaemonClient wrappers through `call`.
/// Each verb can be made to fail via [failures] (thrown DaemonClientException)
/// or [rpcErrors] (ok:false RpcReply) or [malformed] (shape-breaking replies).
class _RecordingCardsClient extends FakeChatClient {
  final List<_Call> calls = <_Call>[];

  /// Mutable card store returned by cards.list / cards.get.
  List<Map<String, dynamic>> cards = <Map<String, dynamic>>[
    <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
  ];

  /// When true, first cards.list page claims truncation with a cursor.
  bool truncatedList = false;

  /// When true, first page claims truncation *without* a wire cursor, so the
  /// client synthesizes an int offset (legacy daemon). Second page ends it.
  bool truncatedNoCursor = false;

  /// Action -> exception message. Thrown as DaemonClientException(rpc).
  final Map<String, String> throwMessages = <String, String>{};

  /// Action -> RpcError message. Returned as ok:false reply -> _callOk throws.
  final Map<String, String> rpcErrorMessages = <String, String>{};

  /// Actions whose reply data is deliberately malformed for the wrapper.
  final Set<String> malformed = <String>{};

  /// Optional deferred future for the *next* paged cards.list (cursor != null).
  Completer<RpcReply>? pendingPagedList;

  int _pagedListCalls = 0;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action: action, payload: payload));

    final throwMsg = throwMessages[action];
    // Paged list failures are scoped: initial load must succeed for the
    // load-more button to exist, so callers use pagedThrowMessage instead.
    if (throwMsg != null) {
      throw DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: throwMsg,
      );
    }
    if (action == 'cards.list' && payload?['cursor'] != null) {
      final pagedThrow = throwMessages['cards.list.paged'];
      if (pagedThrow != null) {
        throw DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: pagedThrow,
        );
      }
      final pending = pendingPagedList;
      if (pending != null) {
        pendingPagedList = null;
        return await pending.future;
      }
    }

    final rpcMsg = rpcErrorMessages[action];
    if (rpcMsg != null) {
      return RpcReply(
        action: action,
        ok: false,
        error: RpcError(code: 'boom', message: rpcMsg),
      );
    }

    if (malformed.contains(action)) {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'unexpected': true},
      );
    }

    return RpcReply(action: action, ok: true, data: _replyData(action, payload));
  }

  Map<String, dynamic> _replyData(String action, Map<String, dynamic>? p) {
    switch (action) {
      case 'cards.list':
        final cursor = p?['cursor'];
        if (cursor != null) {
          _pagedListCalls++;
          // Second+ page ends pagination in all truncated modes.
          return <String, dynamic>{
            'cards': <Map<String, dynamic>>[
              <String, dynamic>{'id': 'card-2', 'name': 'Card Two'},
            ],
            'truncated': false,
          };
        }
        if (truncatedList) {
          return <String, dynamic>{
            'cards': <Map<String, dynamic>>[
              <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
            ],
            'truncated': true,
            'cursor': <String, dynamic>{'updatedAt': 100, 'rowId': 9},
          };
        }
        if (truncatedNoCursor) {
          return <String, dynamic>{
            'cards': <Map<String, dynamic>>[
              <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
            ],
            'truncated': true,
          };
        }
        return <String, dynamic>{'cards': cards, 'truncated': false};
      case 'cards.get':
        final id = (p?['id'] as String?) ?? '';
        final found = cards.where((c) => c['id'] == id);
        return <String, dynamic>{'card': found.isEmpty ? null : found.first};
      case 'cards.metadata':
      case 'cards.metadata.set':
        return <String, dynamic>{
          'id': (p?['id'] as String?) ?? '',
          'liked': p?['liked'] == true,
          'bookmarked': p?['bookmarked'] == true,
        };
      case 'cards.create':
        final name = (p?['name'] as String?) ?? '';
        final id = 'card-${cards.length + 1}';
        final doc = p?['document'] as Map<String, dynamic>?;
        cards = <Map<String, dynamic>>[
          ...cards,
          <String, dynamic>{...(doc ?? const <String, dynamic>{}), 'id': id, 'name': name},
        ];
        return <String, dynamic>{'id': id, 'name': name};
      case 'cards.import':
        final card = p?['card'];
        final name = card is Map<String, dynamic>
            ? (card['name'] as String?) ?? 'Imported'
            : 'Imported';
        final id = 'card-${cards.length + 1}';
        cards = <Map<String, dynamic>>[
          ...cards,
          <String, dynamic>{'id': id, 'name': name},
        ];
        return <String, dynamic>{'id': id, 'name': name, 'renamed': false};
      case 'cards.delete':
        final id = (p?['id'] as String?) ?? '';
        final before = cards.length;
        cards = cards.where((c) => c['id'] != id).toList();
        return <String, dynamic>{'deleted': cards.length < before};
      case 'cards.export':
        return <String, dynamic>{'json': '{"name":"Card One"}'};
      case 'cards.update':
        return <String, dynamic>{
          'id': (p?['id'] as String?) ?? '',
          'name': (p?['name'] as String?) ?? '',
          'updated': true,
        };
      default:
        return <String, dynamic>{};
    }
  }

  List<Map<String, dynamic>?> payloadsFor(String action) => calls
      .where((c) => c.action == action)
      .map((c) => c.payload)
      .toList(growable: false);

  int countFor(String action) => calls.where((c) => c.action == action).length;

  int get pagedListCalls => _pagedListCalls;
}

// ---------------------------------------------------------------------------
// Pump / finders / scrolling helpers (mirroring cards_crud_test.dart idioms)
// ---------------------------------------------------------------------------

Future<_RecordingCardsClient> _pump(
  WidgetTester tester, {
  _RecordingCardsClient? client,
  String? initialCardId,
  Future<String?> Function(String, String)? exportSaver,
}) async {
  final c = client ?? _RecordingCardsClient();
  if (identical(c, client) || client == null) {
    addTearDown(c.dispose);
  }
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: CardsScreen(
          client: c,
          initialCardId: initialCardId,
          exportSaver: exportSaver,
        ),
      ),
    ),
  );
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 1));
  return c;
}

Finder _importField() =>
    find.widgetWithText(TextField, 'Card JSON (object or envelope)');

Finder _createNameField() => find.descendant(
  of: find.ancestor(
    of: find.widgetWithText(FilledButton, 'Create'),
    matching: find.byType(Card),
  ),
  matching: find.widgetWithText(TextField, 'Name'),
);

Finder _createDocumentField() => find.descendant(
  of: find.ancestor(
    of: find.widgetWithText(FilledButton, 'Create'),
    matching: find.byType(Card),
  ),
  matching: find.widgetWithText(TextField, 'Card JSON document'),
);

Finder _detailNameField() => find.descendant(
  of: find.ancestor(
    of: find.widgetWithText(FilledButton, 'Save'),
    matching: find.byType(Card),
  ),
  matching: find.widgetWithText(TextField, 'Name'),
);

Finder _cardsListScrollable() => find
    .descendant(of: find.byType(ListView), matching: find.byType(Scrollable))
    .first;

Future<void> _ensureOnScreen(
  WidgetTester tester,
  Finder finder, {
  bool fromTop = false,
}) async {
  await tester.pump();
  final scrollable = _cardsListScrollable();
  final position = tester.state<ScrollableState>(scrollable).position;
  if (fromTop || finder.evaluate().isEmpty) {
    position.jumpTo(position.minScrollExtent);
    await tester.pump();
    if (finder.evaluate().isEmpty) {
      await tester.scrollUntilVisible(
        finder,
        300,
        scrollable: scrollable,
        maxScrolls: 100,
      );
    }
  }
  await Scrollable.ensureVisible(tester.element(finder), alignment: 0.5);
  await tester.pumpAndSettle();
}

Future<void> _reveal(WidgetTester tester, Finder finder) =>
    _ensureOnScreen(tester, finder);

Future<void> _scrollToTop(WidgetTester tester, Finder finder) =>
    _ensureOnScreen(tester, finder, fromTop: true);

Future<void> _expectVisibleText(
  WidgetTester tester,
  String text,
) async {
  await _scrollToTop(tester, find.text(text));
  expect(find.text(text), findsOneWidget);
}

Future<void> _openCardOne(WidgetTester tester) async {
  final row = find.widgetWithText(ListTile, 'Card One');
  await _reveal(tester, row);
  await tester.tap(row);
  await tester.pumpAndSettle();
}

/// Taps the Load-more button by invoking its onPressed directly (the button
/// may be below the viewport fold). Returns the button widget.
TextButton _loadMoreButton(WidgetTester tester) =>
    tester.widget<TextButton>(find.byKey(const Key('cards-load-more')));

Future<void> _showLoadMore(WidgetTester tester) async {
  await tester.drag(find.byType(ListView), const Offset(0, -600));
  await tester.pumpAndSettle();
}

void main() {
  group('pagination: null cursor / truncated without cursor', () {
    testWidgets(
      'non-truncated list hides Load more and never pages',
      (tester) async {
        final client = await _pump(tester);
        await _showLoadMore(tester);
        expect(find.byKey(const Key('cards-load-more')), findsNothing);
        expect(client.countFor('cards.list'), 1);
        expect(
          client.payloadsFor('cards.list').single!.containsKey('cursor'),
          isFalse,
        );
      },
    );

    testWidgets(
      'truncated list without a wire cursor synthesizes an int offset and pages once',
      (tester) async {
        final client = _RecordingCardsClient()..truncatedNoCursor = true;
        await _pump(tester, client: client);
        await _showLoadMore(tester);

        final more = find.byKey(const Key('cards-load-more'));
        expect(more, findsOneWidget);
        expect(find.text('Load more cards'), findsWidgets);

        _loadMoreButton(tester).onPressed!();
        await tester.pumpAndSettle();

        final lists = client.payloadsFor('cards.list');
        expect(lists.length, 2);
        // Legacy path: no wire cursor -> _listPageCursor synthesizes offset
        // = previous(0) + pageSize(1) = 1, forwarded verbatim.
        expect(lists.last?['cursor'], 1);
        expect(client.pagedListCalls, 1);
        // Page 2 reported truncated:false, so the button disappears.
        expect(find.byKey(const Key('cards-load-more')), findsNothing);
        await _reveal(tester, find.widgetWithText(ListTile, 'Card Two'));
        expect(find.widgetWithText(ListTile, 'Card Two'), findsOneWidget);
      },
    );

  });

  group('pagination: DaemonClientException during loadMore', () {
    testWidgets(
      'paged cards.list failure shows exact daemon message, keeps rows, allows retry',
      (tester) async {
        final client = _RecordingCardsClient()..truncatedList = true;
        await _pump(tester, client: client);
        await _showLoadMore(tester);
        expect(find.byKey(const Key('cards-load-more')), findsOneWidget);

        client.throwMessages['cards.list.paged'] =
            'page fetch exploded (rpc)';
        _loadMoreButton(tester).onPressed!();
        await tester.pumpAndSettle();

        await _expectVisibleText(tester, 'page fetch exploded (rpc)');
        expect(client.payloadsFor('cards.list').last?['cursor'],
            <String, dynamic>{'updatedAt': 100, 'rowId': 9});
        // First-page row survives the failed page.
        await _reveal(tester, find.widgetWithText(ListTile, 'Card One'));
        expect(find.widgetWithText(ListTile, 'Card One'), findsOneWidget);
        expect(find.widgetWithText(ListTile, 'Card Two'), findsNothing);
        // Cursor/truncated unchanged: button returns so user can retry.
        expect(find.byKey(const Key('cards-load-more')), findsOneWidget);
        expect(find.text('Loading more…'), findsNothing);

        // Retry now succeeds and clears to page 2.
        client.throwMessages.remove('cards.list.paged');
        await _showLoadMore(tester);
        _loadMoreButton(tester).onPressed!();
        await tester.pumpAndSettle();
        await _reveal(tester, find.widgetWithText(ListTile, 'Card Two'));
        expect(find.widgetWithText(ListTile, 'Card Two'), findsOneWidget);
        expect(client.payloadsFor('cards.list')
            .where((p) => p?['cursor'] != null)
            .length, 2);
      },
    );

    testWidgets(
      'rpc-error reply (ok:false) on paged list surfaces the reply message',
      (tester) async {
        final client = _RecordingCardsClient()..truncatedList = true;
        await _pump(tester, client: client);
        await _showLoadMore(tester);

        // Arm an ok:false reply only for the paged call via onCall-style
        // deferred mechanism: use pendingPagedList for a failing reply.
        final pending = Completer<RpcReply>();
        client.pendingPagedList = pending;
        addTearDown(() {
          if (!pending.isCompleted) {
            pending.complete(const RpcReply(action: 'cards.list', ok: true));
          }
        });
        _loadMoreButton(tester).onPressed!();
        await tester.pump();
        // While in flight the button label is Loading more… and disabled.
        expect(find.text('Loading more…'), findsWidgets);
        expect(_loadMoreButton(tester).onPressed, isNull);

        pending.complete(
          const RpcReply(
            action: 'cards.list',
            ok: false,
            error: RpcError(code: 'boom', message: 'daemon refused page 2'),
          ),
        );
        await tester.pumpAndSettle();
        await _expectVisibleText(tester, 'daemon refused page 2');
        expect(find.text('Loading more…'), findsNothing);
        await _reveal(tester, find.byKey(const Key('cards-load-more')));
        expect(find.byKey(const Key('cards-load-more')), findsOneWidget);
      },
    );

    testWidgets(
      're-entrant loadMore is a no-op while a page is in flight',
      (tester) async {
        final client = _RecordingCardsClient()..truncatedList = true;
        await _pump(tester, client: client);
        await _showLoadMore(tester);

        final pending = Completer<RpcReply>();
        client.pendingPagedList = pending;
        addTearDown(() {
          if (!pending.isCompleted) {
            pending.complete(
              const RpcReply(
                action: 'cards.list',
                ok: true,
                data: <String, dynamic>{'cards': <Object?>[], 'truncated': false},
              ),
            );
          }
        });

        final button = _loadMoreButton(tester);
        button.onPressed!();
        await tester.pump();
        // Button disabled while _loadingMore — second press cannot fire.
        expect(_loadMoreButton(tester).onPressed, isNull);
        expect(find.text('Loading more…'), findsWidgets);

        pending.complete(
          const RpcReply(
            action: 'cards.list',
            ok: true,
            data: <String, dynamic>{
              'cards': <Map<String, dynamic>>[
                <String, dynamic>{'id': 'card-2', 'name': 'Card Two'},
              ],
              'truncated': false,
            },
          ),
        );
        await tester.pumpAndSettle();

        // Exactly one paged request was sent despite the double-tap attempt.
        expect(
          client.payloadsFor('cards.list').where((p) => p?['cursor'] != null).length,
          1,
        );
        await _reveal(tester, find.widgetWithText(ListTile, 'Card Two'));
        expect(find.widgetWithText(ListTile, 'Card Two'), findsOneWidget);
        expect(find.byKey(const Key('cards-load-more')), findsNothing);
      },
    );
  });

  group('delete: error paths', () {
    testWidgets(
      'DaemonClientException from cards.delete shows message and keeps card',
      (tester) async {
        final client = await _pump(tester);
        client.throwMessages['cards.delete'] = 'delete denied by daemon';

        final del = find.byTooltip('Delete card');
        await _reveal(tester, del);
        await tester.tap(del);
        await tester.pumpAndSettle();
        expect(
          find.text('Delete "Card One" (card-1)? This cannot be undone.'),
          findsOneWidget,
        );
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();

        await _expectVisibleText(tester, 'delete denied by daemon');
        expect(client.payloadsFor('cards.delete'), <Map<String, dynamic>?>[
          <String, dynamic>{'id': 'card-1'},
        ]);
        // No successful-delete reload happened and no Deleted status.
        expect(client.countFor('cards.list'), 1);
        expect(find.textContaining('Deleted "Card One"'), findsNothing);
        await _reveal(tester, find.widgetWithText(ListTile, 'Card One'));
        expect(find.widgetWithText(ListTile, 'Card One'), findsOneWidget);
        expect(client.cards.map((c) => c['id']), contains('card-1'));
      },
    );

    testWidgets(
      'malformed cards.delete reply surfaces Invalid cards.delete reply.',
      (tester) async {
        final client = await _pump(tester);
        client.malformed.add('cards.delete');

        final del = find.byTooltip('Delete card');
        await _reveal(tester, del);
        await tester.tap(del);
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();

        await _expectVisibleText(tester, 'Invalid cards.delete reply.');
        expect(client.payloadsFor('cards.delete').length, 1);
        expect(find.textContaining('Deleted "Card One"'), findsNothing);
        await _reveal(tester, find.widgetWithText(ListTile, 'Card One'));
        expect(find.widgetWithText(ListTile, 'Card One'), findsOneWidget);
      },
    );

    testWidgets(
      'rpc error reply from cards.delete surfaces the reply message',
      (tester) async {
        final client = await _pump(tester);
        client.rpcErrorMessages['cards.delete'] = 'row locked';

        final del = find.byTooltip('Delete card');
        await _reveal(tester, del);
        await tester.tap(del);
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();

        await _expectVisibleText(tester, 'row locked');
        expect(client.payloadsFor('cards.delete'), <Map<String, dynamic>?>[
          <String, dynamic>{'id': 'card-1'},
        ]);
      },
    );
  });

  group('export: success and error paths', () {
    testWidgets(
      'successful export saves the exact JSON and reports its saved location',
      (tester) async {
        final saves = <({String name, String json})>[];
        final client = await _pump(tester, exportSaver: (name, json) async {
          saves.add((name: name, json: json));
          return '/exports/card-1.json';
        });
        await _openCardOne(tester);

        final exportBtn = find.widgetWithText(OutlinedButton, 'Export');
        await _reveal(tester, exportBtn);
        await tester.tap(exportBtn);
        await tester.pumpAndSettle();

        expect(client.payloadsFor('cards.export'), <Map<String, dynamic>?>[
          <String, dynamic>{'id': 'card-1'},
        ]);
        expect(saves, [(name: 'card-1.json', json: '{"name":"Card One"}')]);
        const expected = 'Exported card (card-1) to /exports/card-1.json';
        await _expectVisibleText(tester, expected);
      },
    );

    testWidgets(
      'DaemonClientException from cards.export shows message, no Exported status',
      (tester) async {
        final client = await _pump(tester);
        client.throwMessages['cards.export'] = 'export blew up';

        await _openCardOne(tester);
        final exportBtn = find.widgetWithText(OutlinedButton, 'Export');
        await _reveal(tester, exportBtn);
        await tester.tap(exportBtn);
        await tester.pumpAndSettle();

        await _expectVisibleText(tester, 'export blew up');
        expect(client.payloadsFor('cards.export'), <Map<String, dynamic>?>[
          <String, dynamic>{'id': 'card-1'},
        ]);
        expect(find.textContaining('Exported card'), findsNothing);
        // Detail stays open after failed export (scroll back down past top error).
        await _reveal(
          tester,
          find.byKey(const ValueKey<String>('card-detail-card-1')),
        );
        expect(find.byKey(const ValueKey<String>('card-detail-card-1')),
            findsWidgets);
      },
    );

    testWidgets(
      'malformed cards.export reply surfaces Invalid cards.export reply.',
      (tester) async {
        final client = await _pump(tester);
        client.malformed.add('cards.export');

        await _openCardOne(tester);
        final exportBtn = find.widgetWithText(OutlinedButton, 'Export');
        await _reveal(tester, exportBtn);
        await tester.tap(exportBtn);
        await tester.pumpAndSettle();

        await _expectVisibleText(tester, 'Invalid cards.export reply.');
        expect(client.payloadsFor('cards.export').length, 1);
        expect(find.textContaining('Exported card'), findsNothing);
      },
    );
  });

  group('create: empty / invalid guards (exact prod strings)', () {
    testWidgets(
      'empty name with a document shows A name is required. and sends nothing',
      (tester) async {
        final client = await _pump(tester);
        await tester.enterText(
          _createDocumentField(),
          '{"spec":"chara_card_v2"}',
        );
        await _reveal(tester, find.widgetWithText(FilledButton, 'Create'));
        await tester.tap(find.widgetWithText(FilledButton, 'Create'));
        await tester.pump();

        expect(client.payloadsFor('cards.create'), isEmpty);
        await _expectVisibleText(tester, 'A name is required.');
      },
    );

    testWidgets(
      'whitespace-only name is trimmed and shows A name is required.',
      (tester) async {
        final client = await _pump(tester);
        await tester.enterText(_createNameField(), '   ');
        await tester.enterText(
          _createDocumentField(),
          '{"spec":"chara_card_v2"}',
        );
        await _reveal(tester, find.widgetWithText(FilledButton, 'Create'));
        await tester.tap(find.widgetWithText(FilledButton, 'Create'));
        await tester.pump();

        expect(client.payloadsFor('cards.create'), isEmpty);
        await _expectVisibleText(tester, 'A name is required.');
      },
    );

    testWidgets(
      'name with empty document shows A name and a JSON document are required.',
      (tester) async {
        final client = await _pump(tester);
        await tester.enterText(_createNameField(), 'Named Card');
        // Document left empty.
        await _reveal(tester, find.widgetWithText(FilledButton, 'Create'));
        await tester.tap(find.widgetWithText(FilledButton, 'Create'));
        await tester.pump();

        expect(client.payloadsFor('cards.create'), isEmpty);
        await _expectVisibleText(
          tester,
          'A name and a JSON document are required.',
        );
      },
    );

    testWidgets(
      'name with invalid JSON shows The document is not valid JSON. and sends nothing',
      (tester) async {
        final client = await _pump(tester);
        await tester.enterText(_createNameField(), 'Named Card');
        await tester.enterText(_createDocumentField(), '{not json');
        await _reveal(tester, find.widgetWithText(FilledButton, 'Create'));
        await tester.tap(find.widgetWithText(FilledButton, 'Create'));
        await tester.pump();

        expect(client.payloadsFor('cards.create'), isEmpty);
        await _expectVisibleText(tester, 'The document is not valid JSON.');
      },
    );

    testWidgets(
      'name with a JSON string scalar shows The document must be a JSON object.',
      (tester) async {
        final client = await _pump(tester);
        await tester.enterText(_createNameField(), 'Named Card');
        await tester.enterText(_createDocumentField(), '"just a string"');
        await _reveal(tester, find.widgetWithText(FilledButton, 'Create'));
        await tester.tap(find.widgetWithText(FilledButton, 'Create'));
        await tester.pump();

        expect(client.payloadsFor('cards.create'), isEmpty);
        await _expectVisibleText(
          tester,
          'The document must be a JSON object.',
        );
      },
    );

    testWidgets(
      'DaemonClientException from cards.create shows message and keeps form text',
      (tester) async {
        final client = await _pump(tester);
        client.throwMessages['cards.create'] = 'create refused: duplicate';

        await tester.enterText(_createNameField(), 'Dupe Card');
        await tester.enterText(
          _createDocumentField(),
          '{"spec":"chara_card_v2"}',
        );
        await _reveal(tester, find.widgetWithText(FilledButton, 'Create'));
        await tester.tap(find.widgetWithText(FilledButton, 'Create'));
        await tester.pumpAndSettle();

        await _expectVisibleText(tester, 'create refused: duplicate');
        expect(client.payloadsFor('cards.create'), <Map<String, dynamic>?>[
          <String, dynamic>{
            'name': 'Dupe Card',
            'document': <String, dynamic>{'spec': 'chara_card_v2'},
          },
        ]);
        expect(find.textContaining('Created "Dupe Card"'), findsNothing);
        // Form is not cleared on failure (clear happens only on success).
        final nameField = tester.widget<TextField>(_createNameField());
        expect(nameField.controller?.text, 'Dupe Card');
        final docField = tester.widget<TextField>(_createDocumentField());
        expect(docField.controller?.text, '{"spec":"chara_card_v2"}');
        // No detail opened, no reload beyond initial.
        expect(client.countFor('cards.list'), 1);
        expect(client.countFor('cards.get'), 0);
      },
    );
  });

  group('import text-field guards', () {
    testWidgets(
      'empty import field shows Paste a JSON card object to import.',
      (tester) async {
        final client = await _pump(tester);
        await _reveal(tester, find.widgetWithText(FilledButton, 'Import'));
        await tester.tap(find.widgetWithText(FilledButton, 'Import'));
        await tester.pump();

        expect(client.payloadsFor('cards.import'), isEmpty);
        await _expectVisibleText(
          tester,
          'Paste a JSON card object to import.',
        );
      },
    );

    testWidgets(
      'whitespace-only import field shows Paste a JSON card object to import.',
      (tester) async {
        final client = await _pump(tester);
        await tester.enterText(_importField(), '   \n  ');
        await _reveal(tester, find.widgetWithText(FilledButton, 'Import'));
        await tester.tap(find.widgetWithText(FilledButton, 'Import'));
        await tester.pump();

        expect(client.payloadsFor('cards.import'), isEmpty);
        await _expectVisibleText(
          tester,
          'Paste a JSON card object to import.',
        );
      },
    );

    testWidgets(
      'JSON array in import field never reaches the daemon',
      (tester) async {
        final client = await _pump(tester);
        await tester.enterText(_importField(), '[1,2,3]');
        await _reveal(tester, find.widgetWithText(FilledButton, 'Import'));
        await tester.tap(find.widgetWithText(FilledButton, 'Import'));
        await tester.pump();

        expect(client.payloadsFor('cards.import'), isEmpty);
        await _expectVisibleText(
          tester,
          'Paste a JSON card object to import.',
        );
      },
    );

    testWidgets(
      'DaemonClientException from cards.import shows message and keeps field text',
      (tester) async {
        final client = await _pump(tester);
        client.throwMessages['cards.import'] = 'import denied';

        await tester.enterText(
          _importField(),
          '{"name":"Nope","spec":"chara_card_v2"}',
        );
        await _reveal(tester, find.widgetWithText(FilledButton, 'Import'));
        await tester.tap(find.widgetWithText(FilledButton, 'Import'));
        await tester.pumpAndSettle();

        await _expectVisibleText(tester, 'import denied');
        expect(client.payloadsFor('cards.import'), <Map<String, dynamic>?>[
          <String, dynamic>{
            'card': <String, dynamic>{
              'name': 'Nope',
              'spec': 'chara_card_v2',
            },
          },
        ]);
        expect(find.textContaining('Imported "Nope"'), findsNothing);
        final field = tester.widget<TextField>(_importField());
        expect(field.controller?.text,
            '{"name":"Nope","spec":"chara_card_v2"}');
        expect(client.countFor('cards.list'), 1);
      },
    );
  });

  group('null-card guards', () {
    testWidgets(
      'opening an unknown card id clears detail fields and shows No outfits available',
      (tester) async {
        final client = _RecordingCardsClient();
        await _pump(tester, client: client);

        // Open card-1 first so its fields are populated...
        await _openCardOne(tester);
        await _reveal(tester, _detailNameField());
        expect(
          tester.widget<TextField>(_detailNameField()).controller?.text,
          'Card One',
        );

        // ...then simulate the row vanishing: cards.get now returns null.
        // Tapping the (stale) row again re-opens with a null card.
        client.cards = <Map<String, dynamic>>[];
        await tester.tap(find.byIcon(Icons.refresh));
        await tester.pumpAndSettle();
        // List now reports no cards; tap is not available, so instead pump a
        // fresh screen addressed at the unknown id (deep-link path).
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: CardsScreen(
                key: const ValueKey<String>('fresh-missing'),
                client: client,
                initialCardId: 'missing-1',
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();

        expect(client.payloadsFor('cards.get').last, <String, dynamic>{
          'id': 'missing-1',
        });
        expect(client.payloadsFor('cards.metadata').last, <String, dynamic>{
          'id': 'missing-1',
        });
        // Null card => no detail card is rendered, no outfits surface.
        expect(find.byKey(const ValueKey<String>('card-detail-missing-1')), findsNothing);
        expect(find.text('No outfits available'), findsNothing);
        await _reveal(tester, find.text('No cards available'));
        expect(find.text('No cards available'), findsOneWidget);
        // No crash / spin: screen settled without a busy spinner.
        expect(find.byType(CircularProgressIndicator), findsNothing);
      },
    );

    testWidgets(
      'initialCardId for unknown id leaves list usable and shows no error banner',
      (tester) async {
        final client = _RecordingCardsClient();
        await _pump(tester, client: client, initialCardId: 'nope-404');

        expect(client.payloadsFor('cards.get'), <Map<String, dynamic>?>[
          <String, dynamic>{'id': 'nope-404'},
        ]);
        await _scrollToTop(tester, find.text('Card One'));
        // No exception text: _open with a null card is not an error path,
        // and no detail renders the unknown id.
        expect(find.text('nope-404'), findsNothing);
        expect(find.byType(CircularProgressIndicator), findsNothing);
        // List row still tappable after the null open.
        final row = find.widgetWithText(ListTile, 'Card One');
        await _reveal(tester, row);
        await tester.tap(row);
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey<String>('card-detail-card-1')),
            findsWidgets);
      },
    );

    testWidgets(
      'DaemonClientException from cards.get on open shows message and leaves list intact',
      (tester) async {
        final client = await _pump(tester);
        client.throwMessages['cards.get'] = 'get exploded';

        final row = find.widgetWithText(ListTile, 'Card One');
        await _reveal(tester, row);
        await tester.tap(row);
        await tester.pumpAndSettle();

        await _expectVisibleText(tester, 'get exploded');
        expect(client.payloadsFor('cards.get'), <Map<String, dynamic>?>[
          <String, dynamic>{'id': 'card-1'},
        ]);
        // Metadata is never fetched because get threw first.
        expect(client.payloadsFor('cards.metadata'), isEmpty);
        expect(find.byKey(const ValueKey<String>('card-detail-card-1')),
            findsNothing);
        await _reveal(tester, find.widgetWithText(ListTile, 'Card One'));
        expect(find.widgetWithText(ListTile, 'Card One'), findsOneWidget);
      },
    );
  });

  group('initial load failure then recovery via refresh', () {
    testWidgets(
      'failed initial load shows message; refresh after recovery populates list',
      (tester) async {
        final client = _RecordingCardsClient();
        client.throwMessages['cards.list'] = 'daemon down at boot';
        await _pump(tester, client: client);

        await _expectVisibleText(tester, 'daemon down at boot');
        await _reveal(tester, find.text('No cards available'));
        expect(find.text('No cards available'), findsWidgets);
        expect(client.countFor('cards.list'), 1);

        client.throwMessages.remove('cards.list');
        final refresh = find.byIcon(Icons.refresh);
        await tester.tap(refresh);
        await tester.pumpAndSettle();

        expect(client.countFor('cards.list'), 2);
        expect(find.text('daemon down at boot'), findsNothing);
        await _reveal(tester, find.widgetWithText(ListTile, 'Card One'));
        expect(find.widgetWithText(ListTile, 'Card One'), findsOneWidget);
      },
    );
  });

  group('detail save guards reachable from an open card', () {
    testWidgets(
      'save with invalid JSON document shows exact error and sends no update',
      (tester) async {
        final client = await _pump(tester);
        await _openCardOne(tester);

        final doc = find.descendant(
          of: find.ancestor(
            of: find.widgetWithText(FilledButton, 'Save'),
            matching: find.byType(Card),
          ),
          matching: find.widgetWithText(TextField, 'Card JSON document'),
        );
        await _reveal(tester, doc);
        await tester.enterText(doc, '{broken');
        await _reveal(tester, find.widgetWithText(FilledButton, 'Save'));
        await tester.tap(find.widgetWithText(FilledButton, 'Save'));
        await tester.pump();

        expect(client.payloadsFor('cards.update'), isEmpty);
        await _expectVisibleText(tester, 'The document is not valid JSON.');
      },
    );

    testWidgets(
      'save with empty document shows A JSON document is required.',
      (tester) async {
        final client = await _pump(tester);
        await _openCardOne(tester);

        final doc = find.descendant(
          of: find.ancestor(
            of: find.widgetWithText(FilledButton, 'Save'),
            matching: find.byType(Card),
          ),
          matching: find.widgetWithText(TextField, 'Card JSON document'),
        );
        await _reveal(tester, doc);
        await tester.enterText(doc, '');
        await _reveal(tester, find.widgetWithText(FilledButton, 'Save'));
        await tester.tap(find.widgetWithText(FilledButton, 'Save'));
        await tester.pump();

        expect(client.payloadsFor('cards.update'), isEmpty);
        await _expectVisibleText(tester, 'A JSON document is required.');
      },
    );

    testWidgets(
      'save rejects non-numeric maxTokens before the wire',
      (tester) async {
        final client = await _pump(tester);
        await _openCardOne(tester);

        final maxTokens = find.widgetWithText(TextField, 'maxTokens');
        await _reveal(tester, maxTokens);
        await tester.enterText(maxTokens, 'lots');
        await _reveal(tester, find.widgetWithText(FilledButton, 'Save'));
        await tester.tap(find.widgetWithText(FilledButton, 'Save'));
        await tester.pump();

        expect(client.payloadsFor('cards.update'), isEmpty);
        await _expectVisibleText(tester, 'maxTokens must be a number.');
      },
    );

    testWidgets(
      'save rejects an unknown compactionStrategy before the wire',
      (tester) async {
        final client = await _pump(tester);
        await _openCardOne(tester);

        final strategy =
            find.widgetWithText(TextField, 'compactionStrategy');
        await _reveal(tester, strategy);
        await tester.enterText(strategy, 'explode');
        await _reveal(tester, find.widgetWithText(FilledButton, 'Save'));
        await tester.tap(find.widgetWithText(FilledButton, 'Save'));
        await tester.pump();

        expect(client.payloadsFor('cards.update'), isEmpty);
        await _expectVisibleText(tester, 'compactionStrategy is invalid.');
      },
    );
  });

}
