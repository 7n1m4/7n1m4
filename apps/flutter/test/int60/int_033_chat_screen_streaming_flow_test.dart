// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_screen.dart';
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

Widget _hostChat(DaemonClient client, {String? initialSessionId}) => MaterialApp(
  localizationsDelegates: AppLocalizations.localizationsDelegates,
  supportedLocales: AppLocalizations.supportedLocales,
  home: Scaffold(
    body: ChatScreen(
      client: client,
      initialSessionId: initialSessionId,
    ),
  ),
);

/// Enters [text], taps Send, and pumps enough for the ack + first delta.
Future<void> _sendMessage(
  WidgetTester tester,
  String text, {
  bool viaSendIcon = true,
}) async {
  await tester.enterText(
    find.widgetWithText(TextField, 'Message'),
    text,
  );
  await _pumpMicrotasks(tester);
  await tester.tap(
    viaSendIcon ? find.byIcon(Icons.send) : find.byIcon(Icons.stop),
  );
  await _pumpMicrotasks(tester, steps: 10);
}

void main() {
  group('ChatScreen streaming flow (MockDaemonServer)', () {
    testWidgets(
      'send renders user bubble then assistant streamed delta chunks',
      (WidgetTester tester) async {
        final env = await _connectMock(tester);
        final server = env.server;

        server.nextChatReply = 'Hello from the assistant';

        await tester.pumpWidget(_hostChat(env.client, initialSessionId: 's1'));
        await _pumpMicrotasks(tester, steps: 10);

        await _sendMessage(tester, 'Hello');

        // User bubble is committed locally.
        expect(find.textContaining('Hello'), findsWidgets);
        // Assistant bubble renders the streamed reply.
        expect(
          find.textContaining('Hello from the assistant'),
          findsOneWidget,
        );
        expect(find.byIcon(Icons.stop), findsNothing);
        expect(find.byIcon(Icons.send), findsOneWidget);
      },
    );

    testWidgets(
      'streamed token.delta chunks render incrementally',
      (WidgetTester tester) async {
        final env = await _connectMock(tester);
        final server = env.server;

        server.overrideHandler('chat.send', (action, payload) {
          final sid = payload['sessionId'] as String;
          scheduleMicrotask(() {
            server.emitEvent('token.delta', <String, dynamic>{
              'session_id': sid,
              'message_id': 'msg-incr',
              'delta': 'First part',
              'index': 0,
              'final': false,
            });
            server.emitEvent('token.delta', <String, dynamic>{
              'session_id': sid,
              'message_id': 'msg-incr',
              'delta': ' Second part',
              'index': 1,
              'final': true,
              'reason': 'complete',
            });
          });
          return <String, dynamic>{
            'sessionId': sid,
            'messageId': 'msg-incr',
            'accepted': true,
          };
        });

        await tester.pumpWidget(_hostChat(env.client, initialSessionId: 's1'));
        await _pumpMicrotasks(tester, steps: 10);

        await _sendMessage(tester, 'Stream this');

        expect(find.textContaining('First part'), findsOneWidget);
        expect(
          find.textContaining('First part Second part'),
          findsOneWidget,
        );
        expect(find.byIcon(Icons.stop), findsNothing);
      },
    );

    testWidgets(
      'ACT markers are stripped from visible transcript bubbles',
      (WidgetTester tester) async {
        final env = await _connectMock(tester);
        final server = env.server;

        server.overrideHandler('chat.send', (action, payload) {
          final sid = payload['sessionId'] as String;
          const reply =
              '<|ACT:joy|>Sunlight fills the studio! '
              '<|ACT:emotion:happy:0.9|>Ready to build.';
          const split = reply.length ~/ 2;
          scheduleMicrotask(() {
            server.emitEvent('token.delta', <String, dynamic>{
              'session_id': sid,
              'message_id': 'msg-act',
              'delta': reply.substring(0, split),
              'index': 0,
              'final': false,
            });
            server.emitEvent('token.delta', <String, dynamic>{
              'session_id': sid,
              'message_id': 'msg-act',
              'delta': reply.substring(split),
              'index': 1,
              'final': true,
              'reason': 'complete',
            });
          });
          return <String, dynamic>{
            'sessionId': sid,
            'messageId': 'msg-act',
            'accepted': true,
          };
        });

        await tester.pumpWidget(_hostChat(env.client, initialSessionId: 's1'));
        await _pumpMicrotasks(tester, steps: 10);

        await _sendMessage(tester, 'How is the studio?');

        // Allow both deltas to arrive and apply.
        await _pumpMicrotasks(tester, steps: 10);

        expect(
          find.textContaining('Sunlight fills the studio! Ready to build.'),
          findsOneWidget,
        );
        expect(find.textContaining('<|ACT:'), findsNothing);
      },
    );

    testWidgets(
      'cancelling an in-flight turn records chat.cancel and returns to Send',
      (WidgetTester tester) async {
        final env = await _connectMock(tester);
        final server = env.server;

        server.overrideHandler('chat.send', (action, payload) {
          final sid = payload['sessionId'] as String;
          scheduleMicrotask(() {
            server.emitEvent('token.delta', <String, dynamic>{
              'session_id': sid,
              'message_id': 'msg-cancel',
              'delta': 'Partial stream in progress...',
              'index': 0,
              'final': false,
            });
          });
          return <String, dynamic>{
            'sessionId': sid,
            'messageId': 'msg-cancel',
            'accepted': true,
          };
        });

        await tester.pumpWidget(_hostChat(env.client, initialSessionId: 's1'));
        await _pumpMicrotasks(tester, steps: 10);

        await _sendMessage(tester, 'Cancel this turn');

        expect(
          find.textContaining('Partial stream in progress...'),
          findsOneWidget,
        );
        expect(find.byIcon(Icons.stop), findsOneWidget);

        await tester.tap(find.byIcon(Icons.stop));
        await _pumpMicrotasks(tester, steps: 10);

        expect(
          server.recordedCalls.any((c) => c.action == 'chat.cancel'),
          isTrue,
        );
        expect(find.byIcon(Icons.send), findsOneWidget);
        // Stop releases the composer but does not discard already-rendered
        // partial text; the bubble remains on screen.
        expect(
          find.textContaining('Partial stream in progress...'),
          findsOneWidget,
        );
      },
    );

    testWidgets(
      'chat.send RPC error surfaces as composer error and returns to Send',
      (WidgetTester tester) async {
        final env = await _connectMock(tester);
        final server = env.server;

        server.failNext('chat.send', 'rpc_internal', 'upstream unavailable');

        await tester.pumpWidget(_hostChat(env.client, initialSessionId: 's1'));
        await _pumpMicrotasks(tester, steps: 10);

        await _sendMessage(tester, 'This will fail');

        expect(find.textContaining('upstream unavailable'), findsOneWidget);
        expect(find.byIcon(Icons.send), findsOneWidget);
        expect(find.byIcon(Icons.stop), findsNothing);
      },
    );

    testWidgets(
      'stream terminal reason=error surfaces chat-stream-error and removes partial bubble',
      (WidgetTester tester) async {
        final env = await _connectMock(tester);
        final server = env.server;

        server.overrideHandler('chat.send', (action, payload) {
          final sid = payload['sessionId'] as String;
          scheduleMicrotask(() {
            server.emitEvent('token.delta', <String, dynamic>{
              'session_id': sid,
              'message_id': 'msg-error',
              'delta': 'Started but failing',
              'index': 0,
              'final': false,
            });
          });
          return <String, dynamic>{
            'sessionId': sid,
            'messageId': 'msg-error',
            'accepted': true,
          };
        });

        await tester.pumpWidget(_hostChat(env.client, initialSessionId: 's1'));
        await _pumpMicrotasks(tester, steps: 10);

        await _sendMessage(tester, 'Failing turn');

        // Partial delta has arrived and rendered.
        expect(find.textContaining('Started but failing'), findsOneWidget);
        expect(find.byIcon(Icons.stop), findsOneWidget);

        // Now send the error terminal to close the turn with failure.
        await tester.runAsync(() => Future<void>.delayed(Duration.zero));
        server.emitEvent('token.delta', <String, dynamic>{
          'session_id': 's1',
          'message_id': 'msg-error',
          'delta': '',
          'index': 1,
          'final': true,
          'reason': 'error',
        });
        await _pumpMicrotasks(tester, steps: 10);

        expect(find.byKey(const Key('chat-stream-error')), findsOneWidget);
        expect(
          find.textContaining('Chat response failed. Please try again.'),
          findsOneWidget,
        );
        expect(find.textContaining('Started but failing'), findsNothing);
        expect(find.byIcon(Icons.stop), findsNothing);
        expect(find.byIcon(Icons.send), findsOneWidget);
      },
    );

    testWidgets(
      'empty draft does not trigger chat.send',
      (WidgetTester tester) async {
        final env = await _connectMock(tester);
        final server = env.server;

        await tester.pumpWidget(_hostChat(env.client, initialSessionId: 's1'));
        await _pumpMicrotasks(tester, steps: 10);

        await tester.enterText(
          find.widgetWithText(TextField, 'Message'),
          '   ',
        );
        await _pumpMicrotasks(tester);
        await tester.tap(find.byIcon(Icons.send));
        await _pumpMicrotasks(tester, steps: 10);

        expect(
          server.recordedCalls.where((c) => c.action == 'chat.send'),
          isEmpty,
        );
        expect(find.byIcon(Icons.send), findsOneWidget);
      },
    );
  });
}
