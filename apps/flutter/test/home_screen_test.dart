// SPDX-License-Identifier: GPL-3.0-or-later

// Focused regression: the home status card must never render a raw daemon
// error. RPC handler messages may carry URLs, config paths or credentials.

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/home/home_screen.dart';

import 'support/fakes.dart';

void main() {
  testWidgets('home screen shows a safe message, never the raw error',
      (tester) async {
    const secret = 'rpc failed: /etc/shadow token=abc123 at wss://user:pw@host/x';
    final client = ErrorStatusClient(const DaemonStatus(
      state: DaemonConnectionState.failed,
      error: DaemonClientException(
        kind: DaemonFailureKind.rpc,
        code: 'rpc_actions_disabled',
        message: secret,
      ),
    ));

    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: HomeScreen(client: client)),
    ));

    expect(find.textContaining('/etc/shadow'), findsNothing);
    expect(find.textContaining('token=abc123'), findsNothing);
    expect(find.textContaining('wss://user:pw@host'), findsNothing);
    expect(
      find.text('The daemon refused this action. Ask the operator to enable it.'),
      findsOneWidget,
    );
  });

  testWidgets('core unavailable renders down states and zero counts',
      (tester) async {
    final client = ErrorStatusClient(const DaemonStatus(
      state: DaemonConnectionState.connected,
      core: CoreStatus(
        app: 'anima',
        version: '9.9.9',
        coreAvailable: false,
        storeAvailable: false,
        storeHealth: 'degraded',
        protocol: 'v2',
        sessionCount: 0,
        messageCount: 0,
      ),
    ));
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: HomeScreen(client: client)),
    ));
    expect(find.text('anima 9.9.9'), findsOneWidget);
    expect(find.text('v2'), findsOneWidget);
    expect(find.text('unavailable'), findsOneWidget);
    expect(find.text('degraded (down)'), findsOneWidget);
    expect(find.text('0'), findsNWidgets(2));
    expect(find.text('—'), findsNWidgets(2));
    expect(find.textContaining('No core.status snapshot yet'), findsNothing);
  });

  testWidgets('rebuild recovers from transient status failure', (tester) async {
    final client = _RecoveringStatusClient(const DaemonStatus(
      state: DaemonConnectionState.failed,
      host: 'gateway.local',
      error: DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: 'transient secret token=abc123',
      ),
    ));
    addTearDown(client.closeController);

    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: HomeScreen(client: client)),
    ));
    expect(find.textContaining('token=abc123'), findsNothing);
    expect(find.text('gateway.local'), findsOneWidget);

    client.emit(const DaemonStatus(
      state: DaemonConnectionState.connected,
      host: 'gateway.local',
      attempt: 2,
      core: CoreStatus(
        app: 'anima',
        version: '1.2.3',
        coreAvailable: true,
        storeAvailable: true,
        storeHealth: 'ok',
        protocol: 'v1',
        sessionCount: 7,
        messageCount: 42,
      ),
    ));
    await tester.pump();

    expect(find.text('anima 1.2.3'), findsOneWidget);
    expect(find.text('v1'), findsOneWidget);
    expect(find.text('available'), findsOneWidget);
    expect(find.text('ok (up)'), findsOneWidget);
    expect(find.text('7'), findsOneWidget);
    expect(find.text('42'), findsOneWidget);
    expect(find.text('2'), findsOneWidget);
    expect(find.textContaining('token=abc123'), findsNothing);
    expect(find.textContaining('DaemonClientException'), findsNothing);
  });
}

class _RecoveringStatusClient extends DaemonClient {
  _RecoveringStatusClient(this._status)
      : super(transportFactory: () => throw StateError('no transport'));

  final StreamController<DaemonStatus> _controller =
      StreamController<DaemonStatus>.broadcast();
  DaemonStatus _status;

  @override
  Stream<DaemonStatus> get statusStream => _controller.stream;

  @override
  DaemonStatus get snapshot => _status;

  void emit(DaemonStatus status) {
    _status = status;
    _controller.add(status);
  }

  void closeController() => _controller.close();
}
