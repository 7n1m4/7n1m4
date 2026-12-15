// SPDX-License-Identifier: GPL-3.0-or-later

// Sessions UI breadth: filtering is local presentation over the daemon's
// sessions.list result, and the new-chat action opens a fresh ChatScreen
// without writing session state from the client.

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_screen.dart';
import 'package:anima_control/features/sessions/sessions_screen.dart';
import 'package:intl/intl.dart';

import 'support/fakes.dart';

class _SessionsUiClient extends FakeChatClient {
  final List<String> actions = <String>[];
  final List<Map<String, dynamic>?> listPayloads = <Map<String, dynamic>?>[];
  int listCalls = 0;
  final List<Map<String, dynamic>?> forkPayloads = <Map<String, dynamic>?>[];
  final List<Map<String, dynamic>?> activatePayloads =
      <Map<String, dynamic>?>[];

  /// Async sibling of [onCall]: a null reply falls through to the defaults
  /// below, so one verb can be deferred or failed without reimplementing
  /// the rest. Calls are recorded before either handler runs, so handlers
  /// must not record them again.
  FutureOr<RpcReply?> Function(String action, Map<String, dynamic>? payload)?
  onCallAsync;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    actions.add(action);
    if (action == 'sessions.list') {
      listPayloads.add(payload);
      listCalls++;
    }
    final pending = onCallAsync;
    if (pending != null) {
      final reply = await pending(action, payload);
      if (reply != null) return reply;
    }
    final handler = onCall;
    if (handler != null) return handler(action, payload);
    if (action == 'sessions.list') {
      final cursor = payload?['cursor'];
      if (cursor != null) {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'sessions': <Map<String, dynamic>>[
              <String, dynamic>{'id': 'gamma', 'title': 'Gamma session'},
            ],
            'truncated': false,
          },
        );
      }
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'sessions': <Map<String, dynamic>>[
            <String, dynamic>{'id': 'alpha', 'title': 'Alpha session'},
            <String, dynamic>{'id': 'beta', 'title': 'Beta session'},
          ],
          'truncated': true,
          'cursor': <String, dynamic>{'updatedAt': 200, 'rowId': 11},
        },
      );
    }
    if (action == 'sessions.auto_title') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'ok': true,
          'session_id': payload?['session_id'],
          'title': 'Auto title',
        },
      );
    }
    if (action == 'sessions.universe.set') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'ok': true,
          'session_id': payload?['session_id'],
          'universe_id': payload?['universe_id'],
        },
      );
    }
    if (action == 'sessions.fork') {
      forkPayloads.add(payload);
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'session_id': '${payload?['session_id']}-fork'},
      );
    }
    if (action == 'sessions.activate') {
      activatePayloads.add(payload);
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'ok': true,
          'session_id': payload?['session_id'],
        },
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  }
}

Future<_SessionsUiClient> _pump(tester, {_SessionsUiClient? client}) async {
  final c = client ?? _SessionsUiClient();
  addTearDown(c.dispose);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(body: SessionsScreen(client: c)),
    ),
  );
  await tester.pump();
  await tester.pump();
  return c;
}

Map<String, dynamic> _sess(String id, String title) => <String, dynamic>{
  'id': id,
  'title': title,
};

RpcReply _listReply(
  String action,
  List<Map<String, dynamic>> rows, {
  bool truncated = false,
  Object? cursor,
}) => RpcReply(
  action: action,
  ok: true,
  data: <String, dynamic>{
    'sessions': rows,
    'truncated': truncated,
    if (cursor != null) 'cursor': cursor,
  },
);

RpcReply _vaultReply(String action, int sessions, int messages) => RpcReply(
  action: action,
  ok: true,
  data: <String, dynamic>{
    'stats': <String, dynamic>{
      'chats': <String, dynamic>{'sessions': sessions, 'messages': messages},
    },
  },
);

String _trailing(WidgetTester tester, String title) =>
    (tester.widget<ListTile>(find.widgetWithText(ListTile, title)).trailing
            as Text)
        .data!;

void _expectCounts(WidgetTester tester, int sessions, int messages) {
  expect(_trailing(tester, 'Session count (core)'), '$sessions');
  expect(_trailing(tester, 'Message count (core)'), '$messages');
  expect(_trailing(tester, 'Chat sessions (vault)'), '$sessions');
  expect(_trailing(tester, 'Chat messages (vault)'), '$messages');
}

Future<void> _jumpToTop(WidgetTester tester) async {
  tester
      .state<ScrollableState>(find.byType(Scrollable).first)
      .position
      .jumpTo(0);
  await tester.pump();
}

Future<void> _tapLoadMore(WidgetTester tester) async {
  await tester.drag(find.byType(ListView), const Offset(0, -1000));
  await tester.pumpAndSettle();
  final more = find.byKey(const Key('sessions-load-more'));
  expect(more, findsOneWidget);
  await tester.ensureVisible(more);
  await tester.pumpAndSettle();
  await tester.tap(more);
  await tester.pump();
}

void main() {
  testWidgets('filter narrows sessions by title and id', (tester) async {
    await _pump(tester);
    await tester.enterText(find.byKey(const Key('sessions-filter')), 'Beta');
    await tester.pump();

    expect(find.widgetWithText(ListTile, 'Alpha session'), findsNothing);
    expect(find.widgetWithText(ListTile, 'Beta session'), findsOneWidget);
  });

  testWidgets('clearing filter keeps deleted session absent', (tester) async {
    final client = _SessionsUiClient();
    addTearDown(client.dispose);
    final sessions = <Map<String, dynamic>>[
      <String, dynamic>{'id': 'alpha', 'title': 'Alpha session'},
      <String, dynamic>{'id': 'beta', 'title': 'Beta session'},
    ];
    client.onCall = (action, payload) {
      client.actions.add(action);
      if (action == 'sessions.list') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'sessions': List<Map<String, dynamic>>.from(sessions),
            'truncated': false,
          },
        );
      }
      if (action == 'sessions.delete') {
        sessions.removeWhere((s) => s['id'] == payload?['sessionId']);
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'deleted': true},
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: SessionsScreen(client: client)),
      ),
    );
    await tester.pump();
    await tester.pump();

    await tester.enterText(find.byKey(const Key('sessions-filter')), 'Beta');
    await tester.pump();
    expect(find.widgetWithText(ListTile, 'Beta session'), findsOneWidget);

    await tester.tap(find.byTooltip('Delete session'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();

    await tester.enterText(find.byKey(const Key('sessions-filter')), '');
    await tester.pump();

    expect(find.widgetWithText(ListTile, 'Alpha session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Beta session'), findsNothing);
  });

  testWidgets('a filter with no matches reports no matches', (tester) async {
    await _pump(tester);
    await tester.enterText(find.byKey(const Key('sessions-filter')), 'missing');
    await tester.pump();

    expect(find.text('No sessions match the filter'), findsOneWidget);
  });
  testWidgets('clearing filter after zero matches restores sessions', (
    tester,
  ) async {
    await _pump(tester);
    await tester.enterText(find.byKey(const Key('sessions-filter')), 'missing');
    await tester.pump();

    expect(find.text('No sessions match the filter'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsNothing);

    await tester.enterText(find.byKey(const Key('sessions-filter')), '');
    await tester.pump();

    expect(find.text('No sessions match the filter'), findsNothing);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Beta session'), findsOneWidget);
  });

  testWidgets('new chat opens a blank ChatScreen without a delete RPC', (
    tester,
  ) async {
    final client = await _pump(tester);
    tester
        .widget<IconButton>(find.byKey(const Key('sessions-new-chat')))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(find.byType(ChatScreen), findsOneWidget);
    expect(client.actions, isNot(contains('sessions.delete')));
  });
  testWidgets('truncated sessions list offers a load-more page', (
    tester,
  ) async {
    final client = await _pump(tester);
    await tester.drag(find.byType(ListView), const Offset(0, -1000));
    await tester.pumpAndSettle();
    final more = find.byKey(const Key('sessions-load-more'));
    expect(more, findsOneWidget);

    tester.widget<TextButton>(more).onPressed!();
    await tester.pump();
    await tester.pump();

    expect(client.listPayloads.last?['cursor'], <String, dynamic>{
      'updatedAt': 200,
      'rowId': 11,
    });
    await tester.drag(find.byType(ListView), const Offset(0, -1000));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(ListTile, 'Gamma session'), findsOneWidget);
    expect(more, findsNothing);
  });

  testWidgets('older sessions append after newer rows', (tester) async {
    final client = await _pump(tester);
    await tester.drag(find.byType(ListView), const Offset(0, -1000));
    await tester.pumpAndSettle();
    tester
        .widget<TextButton>(find.byKey(const Key('sessions-load-more')))
        .onPressed!();
    await tester.pump();
    await tester.pump();
    await tester.pump();
    final titles = tester
        .widgetList<ListTile>(find.byType(ListTile))
        .map((tile) => (tile.title as Text).data)
        .toList();
    expect(
      titles.indexOf('Alpha session'),
      lessThan(titles.indexOf('Gamma session')),
    );
    expect(client.listCalls, 2);
  });

  testWidgets('a refresh during load-more discards the stale page', (
    tester,
  ) async {
    final client = await _pump(tester);
    final oldPage = Completer<RpcReply>();
    client.onCallAsync = (action, payload) {
      if (action == 'sessions.list' && payload?['cursor'] != null) {
        return oldPage.future;
      }
      if (action != 'sessions.list') return null;
      return _listReply(action, [
        _sess('alpha', 'Alpha session'),
      ], truncated: true);
    };
    addTearDown(() {
      if (!oldPage.isCompleted) {
        oldPage.complete(
          const RpcReply(
            action: 'sessions.list',
            ok: true,
            data: <String, dynamic>{},
          ),
        );
      }
    });
    await tester.drag(find.byType(ListView), const Offset(0, -1000));
    await tester.pumpAndSettle();
    tester
        .widget<TextButton>(find.byKey(const Key('sessions-load-more')))
        .onPressed!();
    await tester.pump();
    unawaited(
      tester
          .widget<RefreshIndicator>(find.byType(RefreshIndicator))
          .onRefresh(),
    );
    await tester.pump();
    oldPage.complete(
      const RpcReply(
        action: 'sessions.list',
        ok: true,
        data: <String, dynamic>{
          'sessions': <Map<String, dynamic>>[
            <String, dynamic>{'id': 'gamma', 'title': 'Gamma session'},
          ],
          'truncated': false,
        },
      ),
    );
    await tester.pump();
    await tester.pump();

    expect(find.widgetWithText(ListTile, 'Gamma session'), findsNothing);
  });

  testWidgets('a stale load-more failure after refresh shows no error', (
    tester,
  ) async {
    final client = await _pump(tester);
    final oldPage = Completer<RpcReply>();
    const oldCursor = <String, dynamic>{'updatedAt': 200, 'rowId': 11};
    const newCursor = <String, dynamic>{'updatedAt': 300, 'rowId': 22};
    var cursorRequests = 0;
    client.onCallAsync = (action, payload) {
      if (action != 'sessions.list') return null;
      if (payload?['cursor'] != null) {
        if (++cursorRequests == 1) return oldPage.future;
        return _listReply(action, [_sess('zeta', 'Zeta session')]);
      }
      return _listReply(action, [
        _sess('delta', 'Delta session'),
      ], truncated: true, cursor: newCursor);
    };
    addTearDown(() {
      if (!oldPage.isCompleted) {
        oldPage.complete(
          const RpcReply(
            action: 'sessions.list',
            ok: false,
            error: RpcError(code: 'rpc', message: 'Stale page failed'),
          ),
        );
      }
    });
    await _tapLoadMore(tester);
    expect(client.listPayloads.last?['cursor'], oldCursor);
    expect(
      tester
          .widget<TextButton>(find.byKey(const Key('sessions-load-more')))
          .onPressed,
      isNull,
    );
    await tester
        .widget<RefreshIndicator>(find.byType(RefreshIndicator))
        .onRefresh();
    await tester.pump();
    await tester.pump();
    expect(find.widgetWithText(ListTile, 'Delta session'), findsOneWidget);
    oldPage.complete(
      const RpcReply(
        action: 'sessions.list',
        ok: false,
        error: RpcError(code: 'rpc', message: 'Stale page failed'),
      ),
    );
    await tester.pump();
    await tester.pump();
    await _jumpToTop(tester);
    expect(find.textContaining('Stale page failed'), findsNothing);
    expect(find.widgetWithText(ListTile, 'Delta session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsNothing);
    expect(find.widgetWithText(ListTile, 'Beta session'), findsNothing);
    expect(find.widgetWithText(ListTile, 'Gamma session'), findsNothing);
    expect(client.listPayloads.last?['cursor'], isNull);
    await _tapLoadMore(tester);
    await tester.pumpAndSettle();
    expect(client.listPayloads.last?['cursor'], newCursor);
    expect(find.widgetWithText(ListTile, 'Delta session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Zeta session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Gamma session'), findsNothing);
  });

  testWidgets('a failed refresh releases the stale page lock for retry', (
    tester,
  ) async {
    final client = await _pump(tester);
    final stale = Completer<RpcReply>();
    client.onCallAsync = (action, payload) {
      if (action != 'sessions.list') return null;
      if (payload?['cursor'] != null) return stale.future;
      return RpcReply(
        action: action,
        ok: false,
        error: const RpcError(code: 'rpc', message: 'Refresh failed'),
      );
    };
    final more = find.byKey(const Key('sessions-load-more'));
    await tester.drag(find.byType(ListView), const Offset(0, -1000));
    await tester.pumpAndSettle();
    tester.widget<TextButton>(more).onPressed!();
    await tester.pump();
    await tester
        .widget<RefreshIndicator>(find.byType(RefreshIndicator))
        .onRefresh();
    stale.complete(
      const RpcReply(
        action: 'sessions.list',
        ok: true,
        data: {
          'sessions': [
            {'id': 'stale', 'title': 'Stale'},
          ],
        },
      ),
    );
    await tester.pumpAndSettle();
    client.onCall = null;
    client.onCallAsync = null;
    await tester.drag(find.byType(ListView), const Offset(0, -1000));
    await tester.pumpAndSettle();
    tester.widget<TextButton>(more).onPressed!();
    await tester.pumpAndSettle();
    expect(find.text('Stale'), findsNothing);
    expect(find.text('Gamma session'), findsOneWidget);
  });

  testWidgets('session subtitle shows wire timestamps in Vue date format', (
    tester,
  ) async {
    final created = DateTime(2025, 3, 14, 9, 26);
    final updated = DateTime(2025, 6, 1, 18, 5);
    final client = _SessionsUiClient();
    addTearDown(client.dispose);
    client.onCall = (action, payload) {
      if (action == 'sessions.list') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'sessions': <Map<String, dynamic>>[
              <String, dynamic>{
                'id': 'dated',
                'title': 'Dated session',
                'created_at': created.millisecondsSinceEpoch,
                'updated_at': updated.millisecondsSinceEpoch,
              },
              // A wrong type must not crash the row; it keeps the id fallback.
              <String, dynamic>{
                'id': 'untimed',
                'title': 'Untimed session',
                'created_at': 'not-a-timestamp',
              },
              // toInt() throws on non-finite doubles; guard before converting.
              <String, dynamic>{
                'id': 'nonfinite',
                'title': 'Non-finite session',
                'created_at': double.infinity,
              },
            ],
            'truncated': false,
          },
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: SessionsScreen(client: client)),
      ),
    );
    await tester.pump();
    await tester.pump();

    final format = DateFormat('MMM d, yyyy HH:mm');
    expect(
      find.text(
        '${format.format(created)}\nLast active ${format.format(updated)}',
      ),
      findsOneWidget,
    );
    expect(find.text('untimed'), findsOneWidget);
    expect(find.text('nonfinite'), findsOneWidget);
    expect(find.text('dated'), findsNothing);
  });

  testWidgets('auto-title action calls sessions.auto_title and refreshes', (
    tester,
  ) async {
    final client = await _pump(tester);
    await tester.tap(find.byTooltip('Auto-title session').first);
    await tester.pumpAndSettle();
    expect(client.actions, contains('sessions.auto_title'));
    expect(find.textContaining('Auto-titled session'), findsOneWidget);
  });

  testWidgets('set universe action submits the entered universe id', (
    tester,
  ) async {
    final client = await _pump(tester);
    await tester.tap(find.byTooltip('Set universe').first);
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField).last, 'uni-7');
    await tester.tap(find.widgetWithText(FilledButton, 'Set'));
    await tester.pumpAndSettle();
    expect(client.actions, contains('sessions.universe.set'));
    expect(find.textContaining('Set universe for'), findsOneWidget);
  });

  testWidgets('fork action calls sessions.fork and refreshes the list', (
    tester,
  ) async {
    final client = await _pump(tester);
    await tester.tap(find.byTooltip('Fork session').first);
    await tester.pumpAndSettle();

    expect(client.forkPayloads, <Map<String, dynamic>?>[
      <String, dynamic>{'session_id': 'alpha'},
    ]);
    expect(
      find.textContaining('Forked session alpha into alpha-fork'),
      findsOneWidget,
    );
  });

  testWidgets('activate action calls sessions.activate', (tester) async {
    final client = await _pump(tester);
    await tester.tap(find.byTooltip('Activate session').first);
    await tester.pumpAndSettle();

    expect(client.activatePayloads, <Map<String, dynamic>?>[
      <String, dynamic>{'session_id': 'alpha'},
    ]);
    expect(find.textContaining('Activated session alpha'), findsOneWidget);
  });

  testWidgets('load-more failure: same-cursor retry clears the stale error', (
    tester,
  ) async {
    var attempt = 0;
    final client = _SessionsUiClient()
      ..onCallAsync = (action, payload) {
        if (action != 'sessions.list' || payload?['cursor'] == null) {
          return null;
        }
        if (++attempt == 1) {
          return RpcReply(
            action: action,
            ok: false,
            error: const RpcError(code: 'rpc', message: 'Load more failed'),
          );
        }
        return _listReply(action, [_sess('gamma', 'Gamma session')]);
      };
    await _pump(tester, client: client);
    const expectedCursor = <String, dynamic>{'updatedAt': 200, 'rowId': 11};

    await _tapLoadMore(tester);
    await tester.pump();
    // Error sits at list top: jump there without a pull-to-refresh drag.
    await _jumpToTop(tester);
    expect(find.text('Load more failed'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Beta session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Gamma session'), findsNothing);

    await _tapLoadMore(tester);
    await tester.pumpAndSettle();
    expect(client.listPayloads.skip(1).map((p) => p?['cursor']), [
      expectedCursor,
      expectedCursor,
    ]);
    expect(find.widgetWithText(ListTile, 'Gamma session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Beta session'), findsOneWidget);

    // Back at the top: the error must be gone from the tree, not offscreen.
    await _jumpToTop(tester);
    expect(find.text('Load more failed'), findsNothing);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsOneWidget);
  });

  testWidgets('same-key client swap discards the old client pending page', (
    tester,
  ) async {
    _SessionsUiClient counts(int sessions, int messages) {
      final c = _SessionsUiClient();
      addTearDown(c.dispose);
      c.onCallAsync = (action, payload) {
        if (action == 'core.status') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'sessionCount': sessions,
              'messageCount': messages,
            },
          );
        }
        return action == 'vault.status'
            ? _vaultReply(action, sessions, messages)
            : null;
      };
      return c;
    }

    final oldPage = Completer<RpcReply>();
    addTearDown(() {
      if (!oldPage.isCompleted) {
        oldPage.complete(
          const RpcReply(
            action: 'sessions.list',
            ok: true,
            data: <String, dynamic>{},
          ),
        );
      }
    });
    final oldClient = counts(2, 20);
    final oldCounts = oldClient.onCallAsync;
    oldClient.onCallAsync = (action, payload) async {
      if (action == 'sessions.list' && payload?['cursor'] != null) {
        return oldPage.future;
      }
      return oldCounts!(action, payload);
    };
    const hostKey = Key('sessions-screen-host');
    Future<void> swap(_SessionsUiClient c) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SessionsScreen(key: hostKey, client: c),
          ),
        ),
      );
      await tester.pumpAndSettle();
    }

    await swap(oldClient);
    _expectCounts(tester, 2, 20);
    await _tapLoadMore(tester);
    expect(oldClient.listCalls, 2);
    final oldActions = List<String>.from(oldClient.actions);

    final newClient = counts(1, 7);
    final newCounts = newClient.onCallAsync;
    newClient.onCallAsync = (action, payload) async {
      if (action == 'sessions.list') {
        return _listReply(action, [_sess('delta', 'Delta session')]);
      }
      return newCounts!(action, payload);
    };

    await swap(newClient);
    expect(newClient.listCalls, 1);
    expect(oldClient.actions, oldActions);
    expect(oldClient.listCalls, 2);
    await _jumpToTop(tester);
    _expectCounts(tester, 1, 7);
    await tester.ensureVisible(find.widgetWithText(ListTile, 'Delta session'));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(ListTile, 'Delta session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsNothing);
    expect(find.widgetWithText(ListTile, 'Beta session'), findsNothing);

    final newActions = List<String>.from(newClient.actions);
    oldPage.complete(
      _listReply('sessions.list', [
        _sess('stale-gamma', 'Stale gamma session'),
      ]),
    );
    await tester.pump();
    await tester.pump();
    await tester.pump();
    expect(find.widgetWithText(ListTile, 'Stale gamma session'), findsNothing);
    expect(find.widgetWithText(ListTile, 'Delta session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsNothing);
    expect(find.widgetWithText(ListTile, 'Beta session'), findsNothing);
    expect(oldClient.actions, oldActions);
    expect(oldClient.listCalls, 2);
    expect(newClient.actions, newActions);
    expect(newClient.listCalls, 1);
    await _jumpToTop(tester);
    _expectCounts(tester, 1, 7);
    expect(newClient.listCalls, 1);
  });

  testWidgets('pop from new chat refreshes sessions', (tester) async {
    final backend = [_sess('alpha', 'Alpha session')];
    final client = _SessionsUiClient()
      ..onCallAsync = (action, payload) {
        if (action == 'sessions.list') {
          return _listReply(action, List.of(backend));
        }
        return null;
      };
    await _pump(tester, client: client);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Fresh session'), findsNothing);
    expect(client.listCalls, 1);

    await tester.tap(find.byKey(const Key('sessions-new-chat')));
    await tester.pumpAndSettle();
    expect(find.byType(ChatScreen), findsOneWidget);
    // The daemon creates the session behind the chat; pop must reload.
    backend.add(_sess('fresh', 'Fresh session'));
    final callsWhileOpen = client.listCalls;

    Navigator.of(tester.element(find.byType(ChatScreen))).pop();
    await tester.pumpAndSettle();
    expect(find.byType(ChatScreen), findsNothing);
    expect(client.listCalls, greaterThan(callsWhileOpen));
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Fresh session'), findsOneWidget);
  });

  testWidgets('pop from existing session refreshes renamed title', (
    tester,
  ) async {
    final backend = [_sess('alpha', 'Alpha session')];
    final client = _SessionsUiClient()
      ..onCallAsync = (action, payload) {
        if (action == 'sessions.list') {
          return _listReply(action, List.of(backend));
        }
        return null;
      };
    await _pump(tester, client: client);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsOneWidget);
    expect(client.listCalls, 1);

    await tester.tap(find.widgetWithText(ListTile, 'Alpha session'));
    await tester.pumpAndSettle();
    expect(find.byType(ChatScreen), findsOneWidget);
    expect(
      tester.widget<ChatScreen>(find.byType(ChatScreen)).initialSessionId,
      'alpha',
    );
    // Snapshot after ChatScreen settles, so its own list calls cannot
    // satisfy the post-pop reload assertion below.
    backend[0] = _sess('alpha', 'Renamed session');
    final callsBeforePop = client.listCalls;

    Navigator.of(tester.element(find.byType(ChatScreen))).pop();
    await tester.pumpAndSettle();
    expect(find.byType(ChatScreen), findsNothing);
    expect(client.listCalls, greaterThan(callsBeforePop));
    expect(find.widgetWithText(ListTile, 'Renamed session'), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Alpha session'), findsNothing);
  });
}
