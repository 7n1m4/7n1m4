// SPDX-License-Identifier: GPL-3.0-or-later

// Sessions delete: the screen confirms before deleting, reports both the
// "deleted" and the idempotent "already gone" outcomes, and refreshes the list
// from sessions.list afterwards.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/sessions/sessions_screen.dart';

import 'support/fakes.dart';

class _RecordingDeleteClient extends FakeChatClient {
  final List<String> actions = <String>[];
  final List<String> deleted = <String>[];
  bool alreadyGone = false;
  bool deleteFails = false;
  bool listRefreshFails = false;
  List<String> sessionList = <String>['s1'];

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    actions.add(action);
    if (action == 'sessions.delete') {
      deleted.add((payload?['sessionId'] as String?) ?? '');
      if (deleteFails) {
        return const RpcReply(
          action: 'sessions.delete',
          ok: false,
          error: RpcError(code: 'actions_disabled', message: 'actions off'),
        );
      }
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'deleted': !alreadyGone},
      );
    }
    if (action == 'sessions.list') {
      if (listRefreshFails && deleted.isNotEmpty) {
        return const RpcReply(
          action: 'sessions.list',
          ok: false,
          error: RpcError(
            code: 'list_refresh_failed',
            message: 'sessions list refresh failed',
          ),
        );
      }
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'sessions': <Map<String, dynamic>>[
            for (final id in sessionList)
              <String, dynamic>{
                'id': id,
                'title': id == 's1' ? 'first' : 'second',
              },
          ],
        },
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  }
}

Future<_RecordingDeleteClient> _pump(
  tester, {
  List<String>? sessionList,
}) async {
  final client = _RecordingDeleteClient();
  if (sessionList != null) client.sessionList = sessionList;
  addTearDown(client.dispose);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(body: SessionsScreen(client: client)),
    ),
  );
  await tester.pump();
  return client;
}

Future<void> _confirmDeleteFirstSession(WidgetTester tester) async {
  await tester.tap(find.byTooltip('Delete session').first);
  await tester.pumpAndSettle();
  await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
  await tester.pump();
  await tester.pump();
  await tester.pump();
}

void main() {
  testWidgets('cancel leaves the session alone', (tester) async {
    final client = await _pump(tester);

    await tester.tap(find.byTooltip('Delete session'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
    await tester.pumpAndSettle();

    expect(client.deleted, isEmpty);
    expect(find.textContaining('Deleted session'), findsNothing);
  });

  testWidgets('cancel first then confirm deletes only second session', (
    tester,
  ) async {
    final client = await _pump(tester, sessionList: <String>['s1', 's2']);

    await tester.tap(find.byTooltip('Delete session').first);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
    await tester.pumpAndSettle();
    expect(client.deleted, isEmpty);

    await tester.tap(find.byTooltip('Delete session').last);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pump();
    await tester.pump();

    expect(client.deleted, <String>['s2']);
    expect(find.text('Deleted session s2'), findsOneWidget);
    expect(find.text('first'), findsOneWidget);
  });

  testWidgets('confirm deletes and refreshes sessions.list', (tester) async {
    final client = await _pump(tester);
    final listCallsBefore = client.actions
        .where((a) => a == 'sessions.list')
        .length;

    await tester.tap(find.byTooltip('Delete session'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pump();
    await tester.pump();

    expect(client.deleted, <String>['s1']);
    expect(find.text('Deleted session s1'), findsOneWidget);
    expect(
      client.actions.where((a) => a == 'sessions.list').length,
      greaterThan(listCallsBefore),
    );
  });

  testWidgets('a missing session is reported without claiming a delete', (
    tester,
  ) async {
    final client = await _pump(tester);
    client.alreadyGone = true;

    await tester.tap(find.byTooltip('Delete session'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pump();
    await tester.pump();

    expect(client.deleted, <String>['s1']);
    expect(find.text('Session s1 was already gone'), findsOneWidget);
    expect(find.textContaining('Deleted session'), findsNothing);
  });

  testWidgets('a confirmed delete removes the row when the refresh fails', (
    tester,
  ) async {
    final client = await _pump(tester, sessionList: <String>['s1', 's2']);
    client.listRefreshFails = true;

    await _confirmDeleteFirstSession(tester);

    expect(client.deleted, <String>['s1']);
    expect(find.text('first'), findsNothing);
    expect(find.text('second'), findsOneWidget);
    expect(find.text('Deleted session s1'), findsOneWidget);
    expect(find.text('sessions list refresh failed'), findsOneWidget);
  });

  testWidgets('an already-gone delete removes the row when the refresh fails', (
    tester,
  ) async {
    final client = await _pump(tester, sessionList: <String>['s1', 's2']);
    client.alreadyGone = true;
    client.listRefreshFails = true;

    await _confirmDeleteFirstSession(tester);

    expect(client.deleted, <String>['s1']);
    expect(find.text('first'), findsNothing);
    expect(find.text('second'), findsOneWidget);
    expect(find.text('Session s1 was already gone'), findsOneWidget);
    expect(find.textContaining('Deleted session'), findsNothing);
    expect(find.text('sessions list refresh failed'), findsOneWidget);
  });

  testWidgets('a failed delete surfaces the daemon error', (tester) async {
    final client = await _pump(tester);
    client.deleteFails = true;

    await tester.tap(find.byTooltip('Delete session'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pump();
    await tester.pump();

    expect(client.deleted, <String>['s1']);
    expect(find.text('actions off'), findsOneWidget);
    expect(find.text('first'), findsOneWidget);
    expect(find.textContaining('Deleted session'), findsNothing);
  });

  testWidgets('a failed delete of the second row keeps both rows', (
    tester,
  ) async {
    final client = await _pump(tester, sessionList: <String>['s1', 's2']);
    client.deleteFails = true;
    final listCallsBefore = client.actions
        .where((a) => a == 'sessions.list')
        .length;

    await tester.tap(find.byTooltip('Delete session').last);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pump();
    await tester.pump();
    await tester.pump();

    expect(client.deleted, <String>['s2']);
    expect(find.text('actions off'), findsOneWidget);
    expect(find.text('first'), findsOneWidget);
    expect(find.text('second'), findsOneWidget);
    expect(find.textContaining('Deleted session'), findsNothing);
    expect(
      client.actions.where((a) => a == 'sessions.list').length,
      listCallsBefore,
    );
  });
}
