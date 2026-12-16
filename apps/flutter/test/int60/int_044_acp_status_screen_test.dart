// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for AcpStatusScreen wired to
// MockDaemonServer: rendering ACP agents/sessions, pending-permission
// allow/reject interaction, session refresh/stop, and unavailable/error states.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/modules/acp_status_screen.dart';

import '../support/mock_daemon_server.dart';

Future<void> _pumpAsync(WidgetTester tester, {int ticks = 6}) async {
  for (var i = 0; i < ticks; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 5)),
    );
    await tester.pump();
  }
}

Future<({DaemonClient client, MockDaemonServer server})> _connectMock(
  WidgetTester tester, {
  bool allowActions = true,
}) async {
  final pair = await tester.runAsync(() => createConnectedMockClient(
        allowActions: allowActions,
      ));
  final client = pair!.client;
  addTearDown(() async {
    client.dispose();
  });
  return (client: client, server: pair.server);
}

void main() {
  group('AcpStatusScreen (MockDaemonServer)', () {
    testWidgets(
      'renders registered agents and reports session list of an agent command',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2400);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        await tester.pumpWidget(
          MaterialApp(home: AcpStatusScreen(client: client)),
        );
        await _pumpAsync(tester);

        expect(find.text('Registered agents'), findsOneWidget);
        expect(find.text('mock-agent'), findsOneWidget);
        expect(
          find.text('No ACP agent is registered on the daemon.'),
          findsNothing,
        );

        // List sessions of the mocked agent command.
        await tester.enterText(
          find.byWidgetPredicate(
            (widget) =>
                widget is TextField && widget.decoration?.labelText == 'Agent command',
          ),
          'mock-acp-bin',
        );
        await _pumpAsync(tester);

        await tester.tap(find.text('List sessions'));
        await _pumpAsync(tester);

        expect(find.textContaining('session(s) reported by'), findsOneWidget);
      },
    );

    testWidgets(
      'shows the empty-agents notice when the registry is empty',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2400);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        server.overrideHandler('acp.list_agents', (_, __) => <String, dynamic>{
              'agents': <Map<String, dynamic>>[],
            });

        await tester.pumpWidget(
          MaterialApp(home: AcpStatusScreen(client: client)),
        );
        await _pumpAsync(tester);

        expect(
          find.text('No ACP agent is registered on the daemon.'),
          findsOneWidget,
        );
        expect(find.text('mock-agent'), findsNothing);
      },
    );

    testWidgets(
      'run a fresh session and show its final text',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2400);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        await tester.pumpWidget(
          MaterialApp(home: AcpStatusScreen(client: client)),
        );
        await _pumpAsync(tester);

        await tester.enterText(
          find.byWidgetPredicate(
            (widget) =>
                widget is TextField && widget.decoration?.labelText == 'Agent command',
          ),
          'mock-acp-bin',
        );
        await tester.enterText(
          find.byWidgetPredicate(
            (widget) => widget is TextField && widget.decoration?.labelText == 'Prompt',
          ),
          'hello agent',
        );
        await _pumpAsync(tester);

        await tester.tap(find.text('Run'));
        await _pumpAsync(tester);

        expect(
          find.text('mock-acp-reply:hello agent'),
          findsOneWidget,
        );
      },
    );

    testWidgets(
      'pending permission queue: reject removes it and reports rejection',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2400);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        await tester.pumpWidget(
          MaterialApp(home: AcpStatusScreen(client: client)),
        );
        await _pumpAsync(tester);

        // Default policy is 'prompt' ('Ask me'), so a run emits a permission event.
        await tester.enterText(
          find.byWidgetPredicate(
            (widget) =>
                widget is TextField && widget.decoration?.labelText == 'Agent command',
          ),
          'mock-acp-bin',
        );
        await tester.enterText(
          find.byWidgetPredicate(
            (widget) => widget is TextField && widget.decoration?.labelText == 'Prompt',
          ),
          'read secret file',
        );
        await _pumpAsync(tester);

        await tester.tap(find.text('Run'));
        await _pumpAsync(tester);

        expect(find.text('Pending permissions (1)'), findsOneWidget);
        expect(find.text('Allow once'), findsOneWidget);
        expect(find.text('Allow for session'), findsOneWidget);
        expect(find.text('Reject'), findsOneWidget);

        await tester.tap(find.text('Reject'));
        await _pumpAsync(tester);

        expect(find.text('Pending permissions (1)'), findsNothing);
        expect(find.textContaining('Rejected'), findsOneWidget);
      },
    );

    testWidgets(
      'session management lifecycle: load, resume, close, delete, cancel',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2400);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        await tester.pumpWidget(
          MaterialApp(home: AcpStatusScreen(client: client)),
        );
        await _pumpAsync(tester);

        await tester.enterText(
          find.byWidgetPredicate(
            (widget) =>
                widget is TextField && widget.decoration?.labelText == 'Session id',
          ),
          'existing-session-id',
        );
        await _pumpAsync(tester);

        await tester.tap(find.text('Load session'));
        await _pumpAsync(tester);
        expect(find.textContaining('Loaded session'), findsOneWidget);
        expect(find.textContaining('update(s) replayed'), findsOneWidget);

        await tester.tap(find.text('Resume session'));
        await _pumpAsync(tester);
        expect(find.textContaining('Resumed session'), findsOneWidget);

        await tester.tap(find.text('Close session'));
        await _pumpAsync(tester);
        expect(find.textContaining('Closed'), findsOneWidget);

        await tester.tap(find.text('Delete session'));
        await _pumpAsync(tester);
        await tester.tap(find.text('Delete').last);
        await _pumpAsync(tester);
        expect(find.textContaining('Deleted'), findsOneWidget);

        await tester.tap(find.text('Cancel'));
        await _pumpAsync(tester);
        expect(find.textContaining('Cancelled'), findsOneWidget);
      },
    );

    testWidgets(
      'unavailable daemon shows the rpc_not_implemented message verbatim',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2400);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        await tester.pumpWidget(
          MaterialApp(home: AcpStatusScreen(client: client)),
        );
        await _pumpAsync(tester);

        server.failNext(
          'acp.list_agents',
          'rpc_not_implemented',
          'ACP agent registry is not wired on this daemon.',
        );

        await tester.tap(find.byIcon(Icons.refresh));
        await _pumpAsync(tester);

        expect(
          find.textContaining(
            'ACP agent registry is not wired on this daemon.',
          ),
          findsOneWidget,
        );
      },
    );

    testWidgets(
      'streamed acp.event updates render and are bounded to 20, permissions land in queue',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2400);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);

        final (:client, :server) = await _connectMock(tester);

        await tester.pumpWidget(
          MaterialApp(home: AcpStatusScreen(client: client)),
        );
        await _pumpAsync(tester);

        expect(find.textContaining('Updates ('), findsNothing);

        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'update',
          'sessionId': 'sess-stream-1',
          'updateKind': 'tool_call_started',
          'seq': 1,
          'ts_ms': 1000,
        });
        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'update',
          'sessionId': 'sess-stream-1',
          'updateKind': 'agent_message_chunk',
          'text': 'streamed chunk one',
          'seq': 2,
          'ts_ms': 1001,
        });
        server.emitEvent('acp.event', <String, dynamic>{
          'kind': 'permission',
          'sessionId': 'sess-stream-1',
          'requestId': 'req-stream-1',
          'toolCall': <String, dynamic>{'title': 'read_file'},
          'options': <Map<String, dynamic>>[
            <String, dynamic>{
              'optionId': 'allow_once',
              'name': 'Allow once',
              'kind': 'allow_once',
            },
          ],
          'seq': 3,
          'ts_ms': 1002,
        });
        await _pumpAsync(tester);

        expect(find.text('Updates (2)'), findsOneWidget);
        expect(
          find.textContaining('agent_message_chunk: streamed chunk one'),
          findsOneWidget,
        );
        expect(find.text('Pending permissions (1)'), findsOneWidget);

        // Bound to 20: emit 25 more, expect truncation to most recent 20.
        for (var i = 0; i < 25; i++) {
          server.emitEvent('acp.event', <String, dynamic>{
            'kind': 'update',
            'sessionId': 'sess-stream-2',
            'updateKind': 'agent_message_chunk',
            'text': 'bound-chunk-$i',
            'seq': 10 + i,
            'ts_ms': 2000 + i,
          });
        }
        await _pumpAsync(tester);

        expect(find.text('Updates (20)'), findsOneWidget);
        expect(find.textContaining('bound-chunk-24'), findsOneWidget);
        expect(find.textContaining('bound-chunk-0'), findsNothing);
      },
    );
  });
}
