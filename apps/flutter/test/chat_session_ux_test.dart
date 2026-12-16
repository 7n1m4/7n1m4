// SPDX-License-Identifier: MIT

// Chat session/character parity: the chat surface lists persisted sessions,
// starts a new (client-view-only) chat, opens a session through chat.history,
// and exposes the character context from cards.list. No state is written by
// the client: starting a new chat only clears the local transcript until the
// daemon assigns a session id on the next chat.send.

import 'dart:async';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_composer_controller.dart';
import 'package:anima_control/features/chat/chat_screen.dart';

import 'support/fakes.dart';

class _ChatContextClient extends FakeChatClient {
  final List<String> actions = <String>[];
  final List<String> openedSessions = <String>[];
  final List<Map<String, dynamic>?> historyPayloads = <Map<String, dynamic>?>[];
  bool contextFails = false;
  bool singlePageHistory = false;
  Completer<Map<String, dynamic>>? heldCardsGet;
  int cardsGetCalls = 0;
  final List<Map<String, dynamic>?> sentPayloads = <Map<String, dynamic>?>[];
  final List<Completer<RpcReply>> heldSends = <Completer<RpcReply>>[];
  final List<Map<String, dynamic>?> forkPayloads = <Map<String, dynamic>?>[];
  final List<Map<String, dynamic>?> activatePayloads =
      <Map<String, dynamic>?>[];
  bool forkFails = false;
  bool activateFails = false;
  bool paginatedCards = false;
  final List<Map<String, dynamic>?> cardListPayloads =
      <Map<String, dynamic>?>[];
  Completer<void>? activation;
  final List<Completer<RpcReply>> heldHistories = <Completer<RpcReply>>[];

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async {
    cardsGetCalls++;
    final held = heldCardsGet;
    if (held != null) return held.future;
    return super.cardsGet(id);
  }

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    actions.add(action);
    if (contextFails) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'context unavailable',
      );
    }
    if (action == 'chat.send') {
      sentPayloads.add(payload);
      if (heldSends.isNotEmpty) return heldSends.removeAt(0).future;
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
      );
    }
    if (action == 'sessions.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'sessions': <Map<String, dynamic>>[
            <String, dynamic>{'id': 's1', 'title': 'First session'},
            <String, dynamic>{'id': 's2', 'title': 'Second session'},
          ],
        },
      );
    }
    if (action == 'cards.list') {
      cardListPayloads.add(payload);
      if (paginatedCards) {
        final seenCursor = payload?['cursor'];
        const expectedCursor = <String, dynamic>{
          'updatedAt': 100,
          'rowId': 9,
        };
        if (seenCursor == expectedCursor) {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'cards': <Map<String, dynamic>>[
                <String, dynamic>{'id': 'card-2', 'name': 'Card Two Beyond'},
              ],
              'truncated': false,
            },
          );
        }
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'cards': <Map<String, dynamic>>[
              <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
            ],
            'truncated': true,
            'cursor': expectedCursor,
          },
        );
      }
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'cards': <Map<String, dynamic>>[
            <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
          ],
        },
      );
    }
    if (action == 'settings.get') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'settings': <String, dynamic>{'sendMode': 'enter'},
        },
      );
    }
    if (action == 'chat.history') {
      openedSessions.add((payload?['session_id'] as String?) ?? '');
      historyPayloads.add(payload);
      if (heldHistories.isNotEmpty) return heldHistories.removeAt(0).future;
      final cursor = payload?['cursor'];
      if (singlePageHistory) {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'messages': <Map<String, dynamic>>[
              <String, dynamic>{
                'role': 'user',
                'content': 'old message',
                'createdAt': 20,
                'rowId': 7,
              },
            ],
            'truncated': false,
          },
        );
      }
      if (cursor != null) {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'messages': <Map<String, dynamic>>[
              <String, dynamic>{
                'role': 'user',
                'content': 'older message',
                'createdAt': 20,
                'rowId': 4,
              },
            ],
            'truncated': false,
          },
        );
      }
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'messages': <Map<String, dynamic>>[
            <String, dynamic>{
              'role': 'user',
              'content': 'old message',
              'createdAt': 20,
              'rowId': 7,
            },
          ],
          'truncated': true,
          'cursor': <String, dynamic>{'createdAt': 20, 'rowId': 7},
        },
      );
    }
    if (action == 'sessions.activate') {
      activatePayloads.add(payload);
      await activation?.future;
      if (activateFails) {
        throw const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'activate unavailable',
        );
      }
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'ok': true,
          'session_id': payload?['session_id'],
        },
      );
    }
    if (action == 'sessions.fork') {
      forkPayloads.add(payload);
      if (forkFails) {
        throw const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'fork unavailable',
        );
      }
      final source = (payload?['session_id'] as String?) ?? 's1';
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'session_id': '$source-fork'},
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  }
}

Future<_ChatContextClient> _pump(tester, {String? initialSessionId}) async {
  final client = _ChatContextClient();
  addTearDown(client.dispose);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: ChatScreen(client: client, initialSessionId: initialSessionId),
      ),
    ),
  );
  await tester.pump();
  await tester.pump();
  return client;
}

Future<int> _primePersonaCards(tester, _ChatContextClient client) async {
  client.onCall = (String action, Map<String, dynamic>? payload) {
    if (action == 'settings.get') {
      final section = payload?['section'];
      final settings = section == 'cards'
          ? <String, dynamic>{'activeCardId': 'card-1'}
          : <String, dynamic>{};
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'settings': settings},
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  };
  client.emitStatus(DaemonConnectionState.connected);
  await tester.pumpAndSettle();
  return client.cardsGetCalls;
}

typedef _OverflowScenario = ({
  String name,
  Future<void> Function(
    WidgetTester tester,
    _ChatContextClient client,
    Completer<RpcReply> ack,
  )
  run,
});

Future<void> _switchToSession(tester, String title) async {
  await tester.tap(find.byKey(const Key('chat-sessions-button')));
  await tester.pump();
  await tester.ensureVisible(find.widgetWithText(ListTile, title));
  await tester.pump();
  await tester.tap(find.widgetWithText(ListTile, title));
  await tester.pump();
}

void main() {
  testWidgets('chat loads session and character context from the daemon', (
    tester,
  ) async {
    final client = await _pump(tester);

    expect(client.actions, contains('sessions.list'));
    expect(client.actions, contains('cards.list'));
    expect(find.byKey(const Key('chat-sessions-button')), findsOneWidget);
    expect(find.byKey(const Key('chat-character-dropdown')), findsOneWidget);
  });

  testWidgets('character dropdown exposes a card from the second page', (
    tester,
  ) async {
    final client = _ChatContextClient()..paginatedCards = true;
    addTearDown(client.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: ChatScreen(client: client)),
      ),
    );
    await tester.pump();
    await tester.pump();

    final dropdown = tester.widget<DropdownButton<String?>>(
      find.byKey(const Key('chat-character-dropdown')),
    );
    final labels = dropdown.items!
        .map((item) => (item.child as Text).data)
        .toList();
    expect(labels, contains('Card Two Beyond'));
    expect(client.cardListPayloads, hasLength(2));
    expect(client.cardListPayloads[0], containsPair('limit', 200));
    expect(
      client.cardListPayloads[1]?['cursor'],
      <String, dynamic>{'updatedAt': 100, 'rowId': 9},
    );
  });

  testWidgets('session panel starts a new chat without deleting daemon state', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    await tester.tap(find.byKey(const Key('chat-sessions-button')));
    await tester.pump();
    await tester.tap(find.byKey(const Key('chat-new-session')));
    await tester.pump();

    expect(client.actions, isNot(contains('sessions.delete')));
    expect(find.textContaining('Session s1'), findsNothing);
    expect(find.text('New chat'), findsWidgets);
  });

  testWidgets('opening a session replays its history via chat.history', (
    tester,
  ) async {
    final client = await _pump(tester);
    await tester.tap(find.byKey(const Key('chat-sessions-button')));
    await tester.pump();
    await tester.ensureVisible(find.widgetWithText(ListTile, 'First session'));
    await tester.pump();
    await tester.tap(find.widgetWithText(ListTile, 'First session'));
    await tester.pump();
    await tester.pump();

    expect(client.openedSessions, contains('s1'));
    expect(find.text('old message'), findsOneWidget);
  });

  testWidgets('loaded cards remain visible when later context refresh fails', (
    tester,
  ) async {
    final client = await _pump(tester);
    client.contextFails = true;
    await tester.tap(find.byKey(const Key('chat-sessions-button')));
    await tester.pump();
    await tester.tap(find.byKey(const Key('chat-new-session')));
    await tester.pump();
    // No cards list was injected, so the dropdown has no fabricated entries.
    expect(
      tester
          .widget<DropdownButton<String?>>(
            find.byKey(const Key('chat-character-dropdown')),
          )
          .items!
          .length,
      2,
    );
  });

  testWidgets('chat exposes session panel with manage-sessions action', (
    tester,
  ) async {
    await _pump(tester, initialSessionId: 's1');
    await tester.tap(find.byKey(const Key('chat-sessions-button')));
    await tester.pump();
    expect(find.byKey(const Key('chat-new-session')), findsOneWidget);
  });
  testWidgets('older history is loaded on demand with a cursor', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    await tester.pump();

    expect(find.byKey(const Key('chat-load-older-history')), findsOneWidget);
    tester
        .widget<TextButton>(find.byKey(const Key('chat-load-older-history')))
        .onPressed!();
    await tester.pump();
    await tester.pump();

    expect(client.historyPayloads.last?['cursor'], <String, dynamic>{
      'createdAt': 20,
      'rowId': 7,
    });
    expect(find.text('older message'), findsOneWidget);
    expect(find.byKey(const Key('chat-load-older-history')), findsNothing);
  });

  testWidgets('a pending session activation cannot reuse the old cursor', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    final older = find.byKey(const Key('chat-load-older-history'));
    expect(older, findsOneWidget);
    client.activation = Completer<void>();
    await _switchToSession(tester, 'Second session');
    expect(older, findsNothing);
    expect(client.openedSessions, ['s1']);
    client.activation!.complete();
    await tester.pumpAndSettle();
    expect(client.openedSessions, ['s1', 's2']);
    expect(client.historyPayloads.last?['cursor'], isNull);
    expect(find.text('old message'), findsOneWidget);
  });

  testWidgets(
    'late character history cannot replace current conversation',
    (tester) async {
      final client = await _pump(tester, initialSessionId: 's1');
      await tester.pumpAndSettle();
      final heldB = Completer<RpcReply>();
      final heldA = Completer<RpcReply>();
      // s2 history is requested first (late A); s1 history second (current B).
      client.heldHistories.addAll(<Completer<RpcReply>>[heldA, heldB]);
      await _switchToSession(tester, 'Second session');
      await tester.pump();
      await tester.pump();
      expect(client.openedSessions, contains('s2'));
      await _switchToSession(tester, 'First session');
      await tester.pump();
      await tester.pump();
      expect(client.openedSessions, contains('s1'));
      RpcReply historyReply(String content) => RpcReply(
        action: 'chat.history',
        ok: true,
        data: <String, dynamic>{
          'messages': <Map<String, dynamic>>[
            <String, dynamic>{
              'role': 'user',
              'content': content,
              'createdAt': 20,
              'rowId': 7,
            },
          ],
          'truncated': false,
        },
      );
      heldB.complete(historyReply('session B message'));
      await tester.pump();
      await tester.pump();
      heldA.complete(historyReply('session A late message'));
      await tester.pump();
      await tester.pump();
      expect(find.text('session B message'), findsOneWidget);
      expect(find.text('session A late message'), findsNothing);
    },
  );

  test('Stop during persona refresh preserves the uncommitted draft', () async {
    final client = _ChatContextClient();
    addTearDown(client.dispose);
    client.settingsToLoad = {'activeCardId': 'card-1'};
    client.emitStatus(DaemonConnectionState.connected);
    final held = client.heldCardsGet = Completer<Map<String, dynamic>>();
    final committed = <String>[];
    final composer = ChatComposerController(
      client: client,
      sessionId: 's1',
      onMessageCommitted: committed.add,
    );
    addTearDown(composer.dispose);
    composer.input.text = '  keep my draft  ';
    final pending = composer.handleSend();
    await Future<void>.delayed(Duration.zero);
    expect(client.cardsGetCalls, 1);
    expect(await composer.stopGeneration(), isTrue);
    held.complete({'name': 'Late card'});
    expect(await pending, isNull);
    expect(client.sentPayloads, isEmpty);
    expect(committed, isEmpty);
    expect(composer.input.text, '  keep my draft  ');
    expect(composer.isComposing, isFalse);
  });

  test('a stopped provider read cannot dispatch or clear the next draft', () async {
    final client = _ChatContextClient();
    addTearDown(client.dispose);
    client.emitStatus(DaemonConnectionState.connected);
    final held = client.deferredSettings = Completer<Map<String, dynamic>>();
    final composer = ChatComposerController(client: client, sessionId: 's1');
    addTearDown(composer.dispose);
    composer.input.text = 'first';
    final pending = composer.handleSend();
    expect(await composer.stopGeneration(), isTrue);
    client.deferredSettings = null;
    composer.input.text = 'second';
    expect(await composer.handleSend(), 'm-1');
    held.complete({'activeProvider': 'stale'});
    expect(await pending, isNull);
    expect(client.sentPayloads.single?['content'], 'second');
    expect(composer.isActiveTurn('m-1'), isTrue);
    expect(composer.input.text, isEmpty);
  });

  testWidgets('load-older is hidden when history is complete', (tester) async {
    final client = await _pump(tester);
    client.singlePageHistory = true;
    await tester.tap(find.byKey(const Key('chat-sessions-button')));
    await tester.pump();
    await tester.ensureVisible(find.widgetWithText(ListTile, 'First session'));
    await tester.pump();
    await tester.tap(find.widgetWithText(ListTile, 'First session'));
    await tester.pump();
    await tester.pump();

    expect(find.byKey(const Key('chat-load-older-history')), findsNothing);
  });

  testWidgets(
    'chat.send pins the session id typed into before persona refresh',
    (tester) async {
      final client = await _pump(tester, initialSessionId: 's1');
      client.onCall = (String action, Map<String, dynamic>? payload) {
        if (action == 'settings.get') {
          final section = payload?['section'];
          final settings = section == 'cards'
              ? <String, dynamic>{'activeCardId': 'card-1'}
              : <String, dynamic>{};
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{'settings': settings},
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      client.emitStatus(DaemonConnectionState.connected);
      // Let the screen's own card reads settle before pinning the send's read;
      // _loadCardArchetypeKey also calls cards.get during initial context load.
      await tester.pumpAndSettle();
      final cardsGetBaseline = client.cardsGetCalls;
      final held = Completer<Map<String, dynamic>>();
      client.heldCardsGet = held;

      await tester.enterText(find.byType(TextField), 'hello');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pump();
      expect(client.cardsGetCalls, greaterThan(cardsGetBaseline));

      // Switch sessions while the persona refresh is still in flight.
      await tester.tap(find.byKey(const Key('chat-sessions-button')));
      await tester.pump();
      await tester.ensureVisible(
        find.widgetWithText(ListTile, 'Second session'),
      );
      await tester.pump();
      await tester.tap(find.widgetWithText(ListTile, 'Second session'));
      await tester.pump();

      held.complete(<String, dynamic>{
        'name': 'Card One',
        'description': 'A card',
      });
      await tester.pumpAndSettle();

      expect(client.sentPayloads, hasLength(1));
      expect(client.sentPayloads.single?['sessionId'], 's1');
      // The ack belongs to the send's own turn. The user is now on s2, and the
      // screen drops s1 deltas while s2 is visible, so a stale ack must neither
      // drag the composer back to s1 nor leave the Stop lock engaged.
      expect(find.text('Session s2'), findsOneWidget);
      expect(find.text('Session s1'), findsNothing);
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
    },
  );

  testWidgets(
    'a session learned from the first delta does not make its ack stale',
    (tester) async {
      final client = await _pump(tester);
      final baseline = await _primePersonaCards(tester, client);
      final held = Completer<Map<String, dynamic>>();
      client.heldCardsGet = held;

      await tester.enterText(find.byType(TextField), 'hello');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pump();
      expect(client.cardsGetCalls, greaterThan(baseline));

      // The screen learns s1 from the first delta while send is still in flight.
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-stream', delta: 'hi'),
      );
      await tester.pump();
      expect(find.text('Session s1'), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      held.complete(<String, dynamic>{
        'name': 'Card One',
        'description': 'A card',
      });
      await tester.pumpAndSettle();

      expect(client.sentPayloads.single?['sessionId'], '');
      expect(find.text('Session s1'), findsOneWidget);
      // This is still the same streaming turn: its ack must not unlock it.
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.send), findsNothing);
    },
  );

  testWidgets('Stop cancels the session the in-flight send started from', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    await _primePersonaCards(tester, client);
    final ack = Completer<RpcReply>();
    client.heldSends.add(ack);
    await tester.enterText(find.byType(TextField), 'hello');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pump();
    expect(client.sentPayloads.single?['sessionId'], 's1');
    await _switchToSession(tester, 'Second session');
    expect(find.text('Session s2'), findsOneWidget);
    expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

    await tester.tap(find.widgetWithIcon(IconButton, Icons.stop));
    await tester.pumpAndSettle();

    expect(client.cancelledSessions, <String>['s1']);
    ack.complete(const RpcReply(
      action: 'chat.send',
      ok: true,
      data: {'sessionId': 's1', 'messageId': 'm-A'},
    ));
    await tester.pumpAndSettle();
  });

  testWidgets('a late ack from a cancelled send keeps a newer send locked', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    await _primePersonaCards(tester, client);
    final ackA = Completer<RpcReply>();
    client.heldSends.add(ackA);
    await tester.enterText(find.byType(TextField), 'A');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pump();
    expect(client.sentPayloads, hasLength(1));
    await _switchToSession(tester, 'Second session');
    await _switchToSession(tester, 'First session');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.stop));
    await tester.pumpAndSettle();
    expect(client.cancelledSessions, contains('s1'));

    // B starts a fresh turn on s1 while A's ack is still in flight.
    await tester.enterText(find.byType(TextField), 'B');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pumpAndSettle();
    expect(client.sentPayloads, hasLength(2));
    expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

    ackA.complete(
      const RpcReply(
        action: 'chat.send',
        ok: true,
        data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-A'},
      ),
    );
    await tester.pumpAndSettle();

    expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);
    expect(find.widgetWithIcon(IconButton, Icons.send), findsNothing);
  });

  testWidgets('a switch away from a no-session send keeps the target session', (
    tester,
  ) async {
    final client = await _pump(tester);
    final baseline = await _primePersonaCards(tester, client);
    final held = Completer<Map<String, dynamic>>();
    client.heldCardsGet = held;
    await tester.enterText(find.byType(TextField), 'hello');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pump();
    expect(client.cardsGetCalls, greaterThan(baseline));

    await _switchToSession(tester, 'Second session');
    expect(find.text('Session s2'), findsOneWidget);
    held.complete(<String, dynamic>{
      'name': 'Card One',
      'description': 'A card',
    });
    await tester.pumpAndSettle();

    expect(client.sentPayloads.single?['sessionId'], '');
    expect(find.text('Session s2'), findsOneWidget);
    expect(find.text('Session s1'), findsNothing);
    expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
  });

  testWidgets(
    'late terminal frames from an old turn cannot clear a newer turn\'s Stop lock',
    (tester) async {
      final client = await _pump(tester, initialSessionId: 's1');
      final baseline = await _primePersonaCards(tester, client);
      final heldCards = Completer<Map<String, dynamic>>();
      client.heldCardsGet = heldCards;
      final ackA = Completer<RpcReply>();
      final ackB = Completer<RpcReply>();
      client.heldSends
        ..add(ackA)
        ..add(ackB);

      // A starts and suspends inside its held persona read.
      await tester.enterText(find.byType(TextField), 'A');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pump();
      expect(client.cardsGetCalls, greaterThan(baseline));

      // A's first delta binds turn id m-A while its ack is still held.
      heldCards.complete(<String, dynamic>{
        'name': 'Card One',
        'description': 'A card',
      });
      await tester.pumpAndSettle();
      expect(client.sentPayloads, hasLength(1));
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-A', delta: 'from A'),
      );
      await tester.pump();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // Stop cancels A and releases the Stop lock; Send returns.
      await tester.tap(find.widgetWithIcon(IconButton, Icons.stop));
      await tester.pumpAndSettle();
      expect(client.cancelledSessions, contains('s1'));
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);

      // A's ack arrives after the cancel: it must not re-lock the composer.
      ackA.complete(
        const RpcReply(
          action: 'chat.send',
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-A'},
        ),
      );
      await tester.pumpAndSettle();

      // B starts a fresh turn on s1.
      client.heldCardsGet = null;
      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(client.sentPayloads, hasLength(2));
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // B's ack binds turn id m-B; its delta keeps the lock engaged.
      ackB.complete(
        const RpcReply(
          action: 'chat.send',
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-B'},
        ),
      );
      await tester.pumpAndSettle();
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-B', delta: 'from B'),
      );
      await tester.pump();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.send), findsNothing);

      // (a) A session-level cancel carries an EMPTY message_id: it must NOT
      // call finishTurn — stopGeneration already released the lock on ack.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: '',
          delta: '',
          isFinal: true,
          reason: 'cancelled',
        ),
      );
      await tester.pump();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.send), findsNothing);

      // (b) A stale, non-empty final from turn A must not unlock turn B.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-A',
          delta: '',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pump();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.send), findsNothing);
    },
  );

  testWidgets(
    'bubble preserved: empty-mid cancel and stale final do not drop the newer reply',
    (tester) async {
      final client = await _pump(tester, initialSessionId: 's1');
      await _primePersonaCards(tester, client);

      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      // The default chat.send ack returns messageId 'm-1', which binds turn B.
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-1', delta: 'from B'),
      );
      await tester.pump();
      expect(find.text('from B'), findsOneWidget);

      // An empty message_id is a session-level cancel: it must not touch the
      // streaming bubble of turn B.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: '',
          delta: '',
          isFinal: true,
          reason: 'cancelled',
        ),
      );
      await tester.pump();
      expect(find.text('from B'), findsOneWidget);

      // A stale error final from turn A must not drop turn B's bubble either.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-A',
          delta: '',
          isFinal: true,
          reason: 'error',
        ),
      );
      await tester.pump();
      expect(find.text('from B'), findsOneWidget);
    },
  );

  testWidgets(
    'a late ack from a stopped turn cannot poison a newer turn lock',
    (tester) async {
      final client = await _pump(tester, initialSessionId: 's1');
      final baseline = await _primePersonaCards(tester, client);
      final heldCards = Completer<Map<String, dynamic>>();
      client.heldCardsGet = heldCards;
      final ackA = Completer<RpcReply>();
      final ackB = Completer<RpcReply>();
      client.heldSends
        ..add(ackA)
        ..add(ackB);

      // A starts and suspends inside its held persona read.
      await tester.enterText(find.byType(TextField), 'A');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pump();
      expect(client.cardsGetCalls, greaterThan(baseline));

      // A resumes into its held ack, then Stop cancels it while that ack is
      // still in flight.
      heldCards.complete(<String, dynamic>{
        'name': 'Card One',
        'description': 'A card',
      });
      await tester.pumpAndSettle();
      expect(client.sentPayloads, hasLength(1));
      await tester.tap(find.widgetWithIcon(IconButton, Icons.stop));
      await tester.pumpAndSettle();
      expect(client.cancelledSessions, contains('s1'));
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);

      // B starts a fresh turn with its own held ack. Neither turn is bound by
      // an ack before the frames below.
      client.heldCardsGet = null;
      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(client.sentPayloads, hasLength(2));
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // A's dead ack lands first and must not bind its id onto B's turn.
      ackA.complete(
        const RpcReply(
          action: 'chat.send',
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-A'},
        ),
      );
      await tester.pumpAndSettle();
      ackB.complete(
        const RpcReply(
          action: 'chat.send',
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-B'},
        ),
      );
      await tester.pumpAndSettle();

      // B's own delta binds m-B; its real final must unlock the Stop lock.
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-B', delta: 'from B'),
      );
      await tester.pump();
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-B',
          delta: '',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pump();
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
    },
  );

  testWidgets(
    'a stale terminal cannot unlock or mutate an unbound newer turn',
    (tester) async {
      final client = await _pump(tester, initialSessionId: 's1');
      await _primePersonaCards(tester, client);
      final heldAck = Completer<RpcReply>();
      client.heldSends.add(heldAck);

      // B is sending with its ack still held, so no id has been bound.
      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // A's late real-id final must neither bind itself to B nor add text.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-A',
          delta: 'stale',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pump();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.send), findsNothing);
      expect(find.text('stale'), findsNothing);
    },
  );

  testWidgets(
    'terminal-only error final returns Send without a preceding delta',
    (tester) async {
      final client = await _pump(tester, initialSessionId: 's1');
      await _primePersonaCards(tester, client);
      final heldAck = Completer<RpcReply>();
      client.heldSends.add(heldAck);

      // Send B and let its ack bind m-B, but emit NO delta at all. The gateway
      // emits a final:true reason:'error' frame on this path.
      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);
      heldAck.complete(
        const RpcReply(
          action: 'chat.send',
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-B'},
        ),
      );
      await tester.pumpAndSettle();

      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-B',
          delta: '',
          isFinal: true,
          reason: 'error',
        ),
      );
      await tester.pump();
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
    },
  );

  testWidgets('a stale non-terminal delta cannot poison a newer unbound turn', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    final baseline = await _primePersonaCards(tester, client);
    final heldCards = Completer<Map<String, dynamic>>();
    client.heldCardsGet = heldCards;
    final ackA = Completer<RpcReply>();
    final ackB = Completer<RpcReply>();
    client.heldSends
      ..add(ackA)
      ..add(ackB);

    // A's ack binds m-A, then A's delta is attributed.
    await tester.enterText(find.byType(TextField), 'A');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pump();
    expect(client.cardsGetCalls, greaterThan(baseline));
    heldCards.complete(<String, dynamic>{
      'name': 'Card One',
      'description': 'A card',
    });
    await tester.pumpAndSettle();
    ackA.complete(
      const RpcReply(
        action: 'chat.send',
        ok: true,
        data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-A'},
      ),
    );
    await tester.pumpAndSettle();
    client.emitEvent(
      tokenDelta(sessionId: 's1', messageId: 'm-A', delta: 'from A'),
    );
    await tester.pump();
    expect(find.text('from A'), findsOneWidget);

    // Stop A: the composer unlocks and the transcript's streaming state is
    // cleared, so the next delta with m-A looks like a first turn.
    await tester.tap(find.widgetWithIcon(IconButton, Icons.stop));
    await tester.pumpAndSettle();
    expect(client.cancelledSessions, contains('s1'));
    expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);

    // B sends with its ack still held, so no id is bound to B yet.
    client.heldCardsGet = null;
    await tester.enterText(find.byType(TextField), 'B');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pumpAndSettle();
    expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

    // A's late NON-TERMINAL delta arrives while B is unbound. It must not
    // bind m-A onto B's turn.
    client.emitEvent(
      tokenDelta(sessionId: 's1', messageId: 'm-A', delta: 'late A'),
    );
    await tester.pump();

    // B's own ack, delta and final must still complete B's turn.
    ackB.complete(
      const RpcReply(
        action: 'chat.send',
        ok: true,
        data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-B'},
      ),
    );
    await tester.pumpAndSettle();
    client.emitEvent(
      tokenDelta(sessionId: 's1', messageId: 'm-B', delta: 'from B'),
    );
    await tester.pump();
    client.emitEvent(
      tokenDelta(
        sessionId: 's1',
        messageId: 'm-B',
        delta: '',
        isFinal: true,
        reason: 'complete',
      ),
    );
    await tester.pump();
    expect(find.text('from B'), findsOneWidget);
    expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
    expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
  });

  testWidgets(
    'reverse-ordered acks still bind the newest turn and release Stop',
    (tester) async {
      final client = await _pump(tester, initialSessionId: 's1');
      final baseline = await _primePersonaCards(tester, client);
      final heldCards = Completer<Map<String, dynamic>>();
      client.heldCardsGet = heldCards;
      final ackA = Completer<RpcReply>();
      final ackB = Completer<RpcReply>();
      client.heldSends
        ..add(ackA)
        ..add(ackB);

      // A starts and resumes into its held ack.
      await tester.enterText(find.byType(TextField), 'A');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pump();
      expect(client.cardsGetCalls, greaterThan(baseline));
      heldCards.complete(<String, dynamic>{
        'name': 'Card One',
        'description': 'A card',
      });
      await tester.pumpAndSettle();
      expect(client.sentPayloads, hasLength(1));

      // A is cancelled while its ack is still outstanding.
      await tester.tap(find.widgetWithIcon(IconButton, Icons.stop));
      await tester.pumpAndSettle();
      expect(client.cancelledSessions, contains('s1'));

      // B sends with its own held ack.
      client.heldCardsGet = null;
      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(client.sentPayloads, hasLength(2));
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // B's ack lands FIRST, then A's dead ack arrives late.
      ackB.complete(
        const RpcReply(
          action: 'chat.send',
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-B'},
        ),
      );
      await tester.pumpAndSettle();
      ackA.complete(
        const RpcReply(
          action: 'chat.send',
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-A'},
        ),
      );
      await tester.pumpAndSettle();

      // A's late ack must not displace B. B's own delta and final still own
      // the transcript and the Stop lock.
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-B', delta: 'from B'),
      );
      await tester.pump();
      expect(find.text('from B'), findsOneWidget);
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-B',
          delta: '',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pump();
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
    },
  );

  testWidgets(
    'deltas arriving before the ack are replayed once the turn binds',
    (tester) async {
      final client = await _pump(tester, initialSessionId: 's1');
      await _primePersonaCards(tester, client);
      final heldAck = Completer<RpcReply>();
      client.heldSends.add(heldAck);

      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // The first delta beats the chat.send ack: it must be buffered, not
      // committed to the transcript while no turn id is bound yet.
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-B', delta: 'early'),
      );
      await tester.pump();
      expect(find.text('early'), findsNothing);

      // The ack binds m-B and replays that buffered delta in order.
      heldAck.complete(
        const RpcReply(
          action: 'chat.send',
          ok: true,
          data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-B'},
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('early'), findsOneWidget);
    },
  );

  testWidgets('a terminal that beats its own ack still releases Stop', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    await _primePersonaCards(tester, client);
    final heldAck = Completer<RpcReply>();
    client.heldSends.add(heldAck);

    await tester.enterText(find.byType(TextField), 'B');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pumpAndSettle();
    expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

    // The stream pump can emit its final before the chat.send reply arrives.
    client.emitEvent(
      tokenDelta(
        sessionId: 's1',
        messageId: 'm-B',
        delta: '',
        isFinal: true,
        reason: 'error',
      ),
    );
    await tester.pump();

    heldAck.complete(
      const RpcReply(
        action: 'chat.send',
        ok: true,
        data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-B'},
      ),
    );
    await tester.pumpAndSettle();
    expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
    expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
  });

  testWidgets('a terminal after 64 buffered deltas still releases Stop', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    await _primePersonaCards(tester, client);
    final heldAck = Completer<RpcReply>();
    client.heldSends.add(heldAck);

    await tester.enterText(find.byType(TextField), 'B');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pumpAndSettle();
    expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

    // 64 non-terminal deltas fill the bounded early-frame buffer.
    for (var i = 0; i < 64; i++) {
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-B', delta: 'd$i'),
      );
    }
    // The terminal is frame #65. It must be retained even at the delta cap,
    // otherwise no frame ever calls finishTurn and Stop stays latched.
    client.emitEvent(
      tokenDelta(
        sessionId: 's1',
        messageId: 'm-B',
        delta: '',
        isFinal: true,
        reason: 'complete',
      ),
    );
    await tester.pump();

    heldAck.complete(
      const RpcReply(
        action: 'chat.send',
        ok: true,
        data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-B'},
      ),
    );
    await tester.pumpAndSettle();

    expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
    expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
  });

  // Overflow guards. Each scenario gets a fresh screen whose chat.send ack is
  // held, so every frame arrives before a turn id is bound.
  const ackMB = RpcReply(
    action: 'chat.send',
    ok: true,
    data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-B'},
  );

  Future<void> emitDeltas(
    WidgetTester tester,
    _ChatContextClient client,
    int count,
  ) async {
    for (var i = 0; i < count; i++) {
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-B', delta: 'd$i'),
      );
    }
    await tester.pump();
  }

  Future<void> emitTerminal(
    WidgetTester tester,
    _ChatContextClient client,
    String mid,
    String reason,
  ) async {
    client.emitEvent(
      tokenDelta(
        sessionId: 's1',
        messageId: mid,
        delta: '',
        isFinal: true,
        reason: reason,
      ),
    );
    await tester.pump();
  }

  final overflowScenarios = <_OverflowScenario>[
    (
      name: 'P0-2 under-cap boundary: 63 deltas plus a terminal releases Stop',
      run: (tester, client, ack) async {
        await emitDeltas(tester, client, 63);
        await emitTerminal(tester, client, 'm-B', 'complete');
        ack.complete(ackMB);
        await tester.pumpAndSettle();
        expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
        expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
      },
    ),
    (
      name: 'P0-3 cap-raise killer: the 65th non-terminal delta stays dropped',
      run: (tester, client, ack) async {
        await emitDeltas(tester, client, 65);
        await emitTerminal(tester, client, 'm-B', 'complete');
        ack.complete(ackMB);
        await tester.pumpAndSettle();
        // 'd64' is the overflow delta; the cap must still be 64 even though a
        // terminal is separately retained. 'd63' proves replay happened.
        expect(find.textContaining('d64'), findsNothing);
        expect(find.textContaining('d63'), findsOneWidget);
        expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
      },
    ),
    (
      name: 'P0-4 mid filter: a terminal from another mid cannot finalize',
      run: (tester, client, ack) async {
        await emitDeltas(tester, client, 64);
        await emitTerminal(tester, client, 'm-C', 'complete');
        ack.complete(ackMB);
        await tester.pumpAndSettle();
        expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);
        expect(find.widgetWithIcon(IconButton, Icons.send), findsNothing);
        // The owning turn's own terminal still works.
        await emitTerminal(tester, client, 'm-B', 'complete');
        expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
        expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
      },
    ),
    (
      name: 'P0-5 last terminal wins under overflow',
      run: (tester, client, ack) async {
        await emitDeltas(tester, client, 64);
        await emitTerminal(tester, client, 'm-B', 'error');
        await emitTerminal(tester, client, 'm-B', 'complete');
        ack.complete(ackMB);
        await tester.pumpAndSettle();
        expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
        expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
        // 'complete' survived, so the failed-turn bubble discard did not run.
        expect(find.textContaining('d63'), findsOneWidget);
      },
    ),
    (
      name: 'P0-6 clear path: a stale overflow terminal cannot free the next turn',
      run: (tester, client, ack) async {
        await emitDeltas(tester, client, 64);
        await emitTerminal(tester, client, 'm-B', 'complete');
        await tester.tap(find.widgetWithIcon(IconButton, Icons.stop));
        await tester.pumpAndSettle();
        expect(client.cancelledSessions, contains('s1'));
        expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
        // A's dead ack must not replay the stale terminal onto a newer turn.
        ack.complete(ackMB);
        await tester.pumpAndSettle();
        await tester.enterText(find.byType(TextField), 'B');
        await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
        await tester.pumpAndSettle();
        expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);
        expect(find.widgetWithIcon(IconButton, Icons.send), findsNothing);
      },
    ),
  ];

  for (final scenario in overflowScenarios) {
    testWidgets('early-frame overflow: ${scenario.name}', (tester) async {
      final client = await _pump(tester, initialSessionId: 's1');
      await _primePersonaCards(tester, client);
      final ack = Completer<RpcReply>();
      client.heldSends.add(ack);

      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      await scenario.run(tester, client, ack);
    });
  }

  // The screen's sink also guards on isActiveTurn, so a widget-level assertion
  // cannot observe an unfiltered replay. Drive the controller sink directly.
  test('P0-4 sink guard: overflow terminal replay is mid-filtered', () async {
    final client = _ChatContextClient();
    addTearDown(client.dispose);
    client.emitStatus(DaemonConnectionState.connected);
    final ack = Completer<RpcReply>();
    client.heldSends.add(ack);
    final replayedMids = <String>[];
    final composer = ChatComposerController(
      client: client,
      sessionId: 'overflow-sink',
    );
    addTearDown(composer.dispose);
    composer.onEarlyFrame = (data) {
      replayedMids.add(data['message_id'] as String? ?? '');
    };
    composer.input.text = 'B';
    final sending = composer.handleSend();
    for (var i = 0; i < 20 && client.sentPayloads.isEmpty; i++) {
      await Future<void>.delayed(Duration.zero);
    }
    expect(client.sentPayloads, hasLength(1));
    expect(composer.isComposing, isTrue);

    for (var i = 0; i < 64; i++) {
      expect(
        composer.bufferEarlyFrame(
          'm-B',
          tokenDelta(messageId: 'm-B', delta: 'd$i').data,
        ),
        isTrue,
      );
    }
    expect(
      composer.bufferEarlyFrame(
        'm-C',
        tokenDelta(
          messageId: 'm-C',
          delta: '',
          isFinal: true,
          reason: 'complete',
        ).data,
      ),
      isTrue,
    );
    ack.complete(ackMB);
    await sending;

    expect(replayedMids, hasLength(64));
    expect(replayedMids, isNot(contains('m-C')));
  });

  testWidgets('opening a session from the panel mirrors sessions.activate', (
    tester,
  ) async {
    final client = await _pump(tester);
    await tester.tap(find.byKey(const Key('chat-sessions-button')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Second session').first);
    await tester.pumpAndSettle();

    expect(client.activatePayloads, <Map<String, dynamic>?>[
      <String, dynamic>{'session_id': 's2'},
    ]);
    expect(client.openedSessions, contains('s2'));
    expect(find.textContaining('Session s2'), findsOneWidget);
  });

  testWidgets('a failed activate mirror still opens the session', (
    tester,
  ) async {
    final client = await _pump(tester);
    client.activateFails = true;
    await tester.tap(find.byKey(const Key('chat-sessions-button')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Second session').first);
    await tester.pumpAndSettle();

    expect(client.openedSessions, contains('s2'));
    expect(find.byKey(const Key('chat-session-action-error')), findsOneWidget);
    expect(find.textContaining('activate unavailable'), findsOneWidget);
  });

  testWidgets('fork-session button forks the open session and opens the fork', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('chat-fork-session')));
    await tester.pumpAndSettle();

    expect(client.forkPayloads, <Map<String, dynamic>?>[
      <String, dynamic>{'session_id': 's1'},
    ]);
    expect(client.openedSessions, contains('s1-fork'));
    expect(
      find.textContaining('Forked session s1 into s1-fork'),
      findsOneWidget,
    );
  });

  testWidgets('fork-from-here forks through the tapped message inclusively', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    client.singlePageHistory = true;
    await tester.pumpAndSettle();
    expect(find.text('old message'), findsOneWidget);

    await tester.tap(find.byKey(const Key('chat-fork-0')));
    await tester.pumpAndSettle();

    expect(client.forkPayloads, <Map<String, dynamic>?>[
      <String, dynamic>{'session_id': 's1', 'at_index': 1},
    ]);
    expect(
      find.textContaining('Forked session s1 into s1-fork'),
      findsOneWidget,
    );
  });

  testWidgets('a failed fork leaves the open session and transcript in place', (
    tester,
  ) async {
    final client = await _pump(tester, initialSessionId: 's1');
    client.forkFails = true;
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('chat-fork-session')));
    await tester.pumpAndSettle();

    expect(client.forkPayloads, hasLength(1));
    expect(client.openedSessions, isNot(contains('s1-fork')));
    expect(find.textContaining('Session s1'), findsOneWidget);
    expect(find.textContaining('fork unavailable'), findsOneWidget);
  });
}
