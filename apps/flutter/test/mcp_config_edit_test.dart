// SPDX-License-Identifier: GPL-3.0-or-later

import 'dart:async';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/rpc.dart';
import 'package:anima_control/features/modules/mcp_config_screen.dart';

import 'support/fakes.dart';

class _DelayedSaveClient extends FakeChatClient {
  final saved = Completer<void>();
  int loads = 0;
  String command = 'npx';

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (action == 'mcp.config.set') {
      await saved.future;
      command = payload!['filesystem']['command'] as String;
      return RpcReply(action: action, ok: true, data: {'ok': true});
    }
    if (action == 'mcp.config.get') {
      loads++;
      return RpcReply(action: action, ok: true, data: {
        'filesystem': {'transport': 'stdio', 'command': command},
      });
    }
    if (action == 'mcp.status') {
      return RpcReply(action: action, ok: true, data: {
        'servers': ['filesystem'],
      });
    }
    throw StateError('unexpected $action');
  }
}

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

  testWidgets('editing alpha preserves beta args after save', (tester) async {
    final client = FakeChatClient();
    Map<String, dynamic>? captured;
    client.onCall = (action, payload) {
      if (action == 'mcp.config.get') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'alpha': <String, dynamic>{
              'transport': 'stdio',
              'command': 'npx',
              'args': <String>['-y', 'alpha-srv'],
            },
            'beta': <String, dynamic>{
              'transport': 'stdio',
              'command': 'python',
              'args': <String>['--beta-arg'],
            },
          },
        );
      }
      if (action == 'mcp.status') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'servers': <String>['alpha', 'beta'],
          },
        );
      }
      if (action == 'mcp.config.set') {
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

    // Servers are sorted, so the first Edit button belongs to alpha.
    await tester.tap(find.widgetWithText(FilledButton, 'Edit').first);
    await tester.pumpAndSettle();

    await tester.enterText(find.widgetWithText(TextField, 'command'), 'node');
    await tester.pump();

    await tester.tap(find.widgetWithText(FilledButton, 'Save'));
    await tester.pumpAndSettle();

    expect(captured, isNotNull);
    expect(captured!['alpha']['command'], 'node');
    expect(captured!.containsKey('beta'), isFalse);
    // Beta is untouched by alpha's save and still rendered with its args.
    expect(find.text('args: [--beta-arg]'), findsOneWidget);
  });

  for (final dismissal in ['barrier', 'back']) {
    testWidgets('save survives $dismissal and reloads once', (tester) async {
      final client = _DelayedSaveClient();
      await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: McpConfigScreen(client: client))),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, 'Edit'));
      await tester.pumpAndSettle();
      await tester.enterText(find.widgetWithText(TextField, 'command'), 'node');
      await tester.tap(find.widgetWithText(FilledButton, 'Save'));
      await tester.pump();
      if (dismissal == 'barrier') {
        await tester.tapAt(const Offset(5, 5));
      } else {
        await tester.binding.handlePopRoute();
      }
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.byType(AlertDialog), findsOneWidget);
      expect(client.loads, 1);
      client.saved.complete();
      await tester.pumpAndSettle();
      expect(find.byType(AlertDialog), findsNothing);
      expect(client.loads, 2);
      expect(find.text('command: node'), findsOneWidget);
    });
  }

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

  testWidgets('failed edit preserves previously loaded config', (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    var loads = 0;
    client.onCall = (action, payload) {
      if (action == 'mcp.config.get') {
        loads++;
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
        return RpcReply(action: action, ok: true, data: <String, dynamic>{'ok': false});
      }
      throw StateError('unexpected $action');
    };

    await tester.pumpWidget(
      MaterialApp(home: Scaffold(body: McpConfigScreen(client: client))),
    );
    await tester.pumpAndSettle();
    expect(find.text('command: npx'), findsOneWidget);

    await tester.tap(find.widgetWithText(FilledButton, 'Edit'));
    await tester.pumpAndSettle();
    await tester.enterText(find.widgetWithText(TextField, 'command'), 'node');
    await tester.tap(find.widgetWithText(FilledButton, 'Save'));
    await tester.pumpAndSettle();

    expect(find.text('Save failed.'), findsOneWidget);
    expect(find.byType(AlertDialog), findsOneWidget);
    expect(loads, 1);

    await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
    await tester.pumpAndSettle();
    expect(find.byType(AlertDialog), findsNothing);
    expect(find.text('command: npx'), findsOneWidget);
  });
}