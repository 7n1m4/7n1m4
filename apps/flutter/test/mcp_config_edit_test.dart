// SPDX-License-Identifier: GPL-3.0-or-later

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/rpc.dart';
import 'package:anima_control/features/modules/mcp_config_screen.dart';

import 'support/fakes.dart';

void main() {
  testWidgets('edit flow calls mcp.config.set with edited payload', (tester) async {
    final client = FakeChatClient();
    Map<String, dynamic>? captured;
    int setCalls = 0;
    client.onCall = (action, payload) {
      if (action == 'mcp.config.get') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'filesystem': <String, dynamic>{
              'transport': 'stdio',
              'command': 'npx',
              'args': <String>['-y', 'srv'],
            },
          },
        );
      }
      if (action == 'mcp.status') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'servers': <String>['filesystem']},
        );
      }
      if (action == 'mcp.config.set') {
        setCalls++;
        captured = payload;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'ok': true},
        );
      }
      throw StateError('unexpected $action');
    };

    await tester.pumpWidget(
      MaterialApp(home: Scaffold(body: McpConfigScreen(client: client))),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.widgetWithText(FilledButton, 'Edit'));
    await tester.pumpAndSettle();

    final field = find.widgetWithText(TextField, 'command');
    expect(field, findsOneWidget);
    await tester.enterText(field, 'node');
    await tester.pump();

    await tester.tap(find.widgetWithText(FilledButton, 'Save'));
    await tester.pumpAndSettle();

    expect(setCalls, 1);
    expect(captured, isNotNull);
    expect(captured!['filesystem']['command'], 'node');
  });

  testWidgets('cancel edit sends nothing', (tester) async {
    final client = FakeChatClient();
    int setCalls = 0;
    client.onCall = (action, payload) {
      if (action == 'mcp.config.get') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'filesystem': <String, dynamic>{
              'transport': 'stdio',
              'command': 'npx',
            },
          },
        );
      }
      if (action == 'mcp.status') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'servers': <String>['filesystem']},
        );
      }
      if (action == 'mcp.config.set') {
        setCalls++;
        return RpcReply(action: action, ok: true, data: <String, dynamic>{'ok': true});
      }
      throw StateError('unexpected $action');
    };

    await tester.pumpWidget(
      MaterialApp(home: Scaffold(body: McpConfigScreen(client: client))),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.widgetWithText(FilledButton, 'Edit'));
    await tester.pumpAndSettle();

    await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
    await tester.pumpAndSettle();

    expect(setCalls, 0);
  });
}