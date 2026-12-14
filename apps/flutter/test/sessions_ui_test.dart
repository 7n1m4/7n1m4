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

class _DeferredReply implements Exception {
  const _DeferredReply(this.future);
  final Future<RpcReply> future;
}

class _SessionsUiClient extends FakeChatClient {
  final List<String> actions = <String>[];
  final List<Map<String, dynamic>?> listPayloads = <Map<String, dynamic>?>[];
  int listCalls = 0;
  final List<Map<String, dynamic>?> forkPayloads = <Map<String, dynamic>?>[];
  final List<Map<String, dynamic>?> activatePayloads =
      <Map<String, dynamic>?>[];

  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    final handler = onCall;
    if (handler != null) {
      try {
        return handler(action, payload);
      } on _DeferredReply catch (deferred) {
        return await deferred.future;
      }
    }
    actions.add(action);
    if (action == 'sessions.list') {
      listPayloads.add(payload);
      listCalls++;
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

Future<_SessionsUiClient> _pump(tester) async {
  final client = _SessionsUiClient();
  addTearDown(client.dispose);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(body: SessionsScreen(client: client)),
    ),
  );
  await tester.pump();
  await tester.pump();
  return client;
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
    client.onCall = (action, payload) {
      if (action == 'sessions.list' && payload?['cursor'] != null) {
        throw _DeferredReply(oldPage.future);
      }
      client.actions.add(action);
      client.listPayloads.add(payload);
      client.listCalls++;
      if (action == 'core.status' || action == 'vault.status') {
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      }
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'sessions': <Map<String, dynamic>>[
            <String, dynamic>{'id': 'alpha', 'title': 'Alpha session'},
          ],
          'truncated': true,
        },
      );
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
      RpcReply(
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

  testWidgets('a failed refresh releases the stale page lock for retry', (
    tester,
  ) async {
    final client = await _pump(tester);
    final stale = Completer<RpcReply>();
    client.onCall = (action, payload) {
      if (action == 'sessions.list') {
        if (payload?['cursor'] != null) throw _DeferredReply(stale.future);
        return RpcReply(
          action: action,
          ok: false,
          error: const RpcError(code: 'rpc', message: 'Refresh failed'),
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    final more = find.byKey(const Key('sessions-load-more'));
    await tester.drag(find.byType(ListView), const Offset(0, -1000));
    await tester.pumpAndSettle();
    tester.widget<TextButton>(more).onPressed!();
    await tester.pump();
    await tester.widget<RefreshIndicator>(find.byType(RefreshIndicator)).onRefresh();
    stale.complete(const RpcReply(
      action: 'sessions.list',
      ok: true,
      data: {'sessions': [{'id': 'stale', 'title': 'Stale'}]},
    ));
    await tester.pumpAndSettle();
    client.onCall = null;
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
}
