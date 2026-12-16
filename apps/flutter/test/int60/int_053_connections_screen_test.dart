// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for [ConnectionsScreen] wired to
// [MockDaemonServer]: gateway connection status rendering, editing URL/token
// and LAN/loopback config, reconnect/refresh actions, and disconnected/error
// states. All transport goes through an in-memory fake — no live daemon.
//
// MockDaemonServer is wired as each client's transport factory; the client
// never opens a live socket, so no heartbeat/reconnect timers keep
// `pumpAndSettle` from settling deterministically.

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/connections/connections_screen.dart';

import '../support/mock_daemon_server.dart';

/// A client double that emits [DaemonStatus] transitions on demand and
/// records the connect/disconnect callbacks the screen wires through to the
/// settings form. Transport is backed by [MockDaemonServer] but no socket is
// opened, keeping every test offline and deterministic.
class _StatusClient extends DaemonClient {
  _StatusClient({
    required MockDaemonServer mock,
    DaemonStatus initial = const DaemonStatus(state: DaemonConnectionState.disconnected),
  })  : _current = initial,
        super(transportFactory: () => mock);

  final StreamController<DaemonStatus> _status = StreamController<DaemonStatus>.broadcast();
  DaemonStatus _current;

  final List<ConnectionSettings> connectAttempts = <ConnectionSettings>[];
  int disconnectCalls = 0;

  Object? connectError;
  Object? disconnectError;
  Completer<void>? connectGate;

  @override
  Stream<DaemonStatus> get statusStream => _status.stream;

  @override
  DaemonStatus get snapshot => _current;

  void emit(DaemonStatus status) {
    _current = status;
    _status.add(status);
  }

  @override
  Future<void> connect(ConnectionSettings settings) async {
    connectAttempts.add(settings);
    emit(DaemonStatus(state: DaemonConnectionState.connecting, host: settings.host));
    final gate = connectGate;
    if (gate != null) await gate.future;
    final error = connectError;
    if (error != null) throw error;
    emit(DaemonStatus(state: DaemonConnectionState.connected, host: settings.host));
  }

  @override
  Future<void> disconnect() async {
    disconnectCalls++;
    final error = disconnectError;
    if (error != null) throw error;
    emit(const DaemonStatus(state: DaemonConnectionState.disconnected));
  }

  @override
  void dispose() {
    _status.close();
    super.dispose();
  }
}

Future<void> _pumpScreen(WidgetTester tester, DaemonClient client) async {
  tester.view.physicalSize = const Size(1000, 4000);
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(MaterialApp(
    home: Scaffold(body: ConnectionsScreen(client: client)),
  ));
  await tester.pumpAndSettle();
}

/// Count of Text widgets inside the status Card: title, state, [host], [error].
int _cardTextCount(WidgetTester tester) => tester.widgetList(
  find.descendant(of: find.byType(Card), matching: find.byType(Text)),
).length;

Future<void> _enterField(WidgetTester tester, String label, String value) async {
  await tester.enterText(find.widgetWithText(TextFormField, label), value);
  await tester.pump();
}

Future<void> _tapButton(WidgetTester tester, String label) async {
  await tester.tap(find.text(label));
  await tester.pumpAndSettle();
}

_StatusClient _mockClient({bool allowActions = true}) => _StatusClient(
  mock: MockDaemonServer(
    expectedToken: 'int-053-token',
    allowActions: allowActions,
  ),
);

void main() {
  group('ConnectionsScreen rendering (MockDaemonServer)', () {
    testWidgets('connected status renders state, host line, and idle form',
        (tester) async {
      final client = _mockClient();
      addTearDown(client.dispose);

      client.emit(const DaemonStatus(
        state: DaemonConnectionState.connected,
        host: '127.0.0.1',
      ));
      await _pumpScreen(tester, client);

      expect(find.text('Gateway status'), findsOneWidget);
      expect(find.text('connected'), findsOneWidget);
      expect(
        find.descendant(of: find.byType(Card), matching: find.text('127.0.0.1')),
        findsOneWidget,
      );
      expect(_cardTextCount(tester), 3);

      expect(find.text('Connection settings'), findsOneWidget);
      expect(find.text('Detect from daemon'), findsOneWidget);
      expect(find.text('Connect'), findsOneWidget);
      expect(find.text('Disconnect'), findsOneWidget);
      expect(
        tester.widget<OutlinedButton>(
            find.widgetWithText(OutlinedButton, 'Detect from daemon'))
            .onPressed,
        isNotNull,
      );
      expect(
        tester.widget<FilledButton>(find.byType(FilledButton)).onPressed,
        isNotNull,
      );
      expect(
        tester
            .widget<OutlinedButton>(
                find.widgetWithText(OutlinedButton, 'Disconnect'))
            .onPressed,
        isNotNull,
      );
    });

    testWidgets('disconnected status renders no host line',
        (tester) async {
      final client = _mockClient();
      addTearDown(client.dispose);

      client.emit(const DaemonStatus(state: DaemonConnectionState.disconnected));
      await _pumpScreen(tester, client);

      expect(find.text('disconnected'), findsOneWidget);
      expect(
        find.descendant(of: find.byType(Card), matching: find.text('127.0.0.1')),
        findsNothing,
      );
      expect(find.text('null'), findsNothing);
      expect(_cardTextCount(tester), 2);
      expect(find.text('Connection settings'), findsOneWidget);
    });

    testWidgets('failed status renders sanitized error, never raw credentials',
        (tester) async {
      final client = _mockClient();
      addTearDown(client.dispose);

      client.emit(const DaemonStatus(
        state: DaemonConnectionState.failed,
        host: '10.0.0.5',
        error: DaemonClientException(
          kind: DaemonFailureKind.transport,
          code: 'transport',
          message: 'wss://user:secret-token@10.0.0.5:6121/ws?key=abc123',
        ),
      ));
      await _pumpScreen(tester, client);

      expect(find.text('failed'), findsOneWidget);
      expect(find.text('10.0.0.5'), findsOneWidget);
      expect(
        find.text(
            'Could not reach the daemon. Check the host and port, then retry.'),
        findsOneWidget,
      );
      expect(find.textContaining('secret-token'), findsNothing);
      expect(_cardTextCount(tester), 4); // title, state, host, error
    });
  });

  group('ConnectionsScreen editing URL/token/LAN/loopback config', () {
    testWidgets('typed token reaches connect attempt with endpoint defaults',
        (tester) async {
      final client = _mockClient();
      addTearDown(client.dispose);

      await _pumpScreen(tester, client);
      await _enterField(tester, 'Auth token', 'token-xyz');
      await _tapButton(tester, 'Connect');

      expect(client.connectAttempts, hasLength(1));
      final attempt = client.connectAttempts.single;
      expect(attempt.host, ConnectionSettings.defaultHost);
      expect(attempt.port, ConnectionSettings.defaultPort);
      expect(attempt.scheme, ConnectionSettings.defaultScheme);
      expect(attempt.authToken, 'token-xyz');
      expect(attempt.caCertPath, isNull);
    });

    testWidgets('non-loopback host/port derive wss fail-closed helper',
        (tester) async {
      final client = _mockClient();
      addTearDown(client.dispose);

      await _pumpScreen(tester, client);
      await _enterField(tester, 'Host', '192.168.1.20');
      await _enterField(tester, 'Port', '7000');
      await _enterField(tester, 'Auth token', 'tok-lan');
      await tester.pumpAndSettle();

      expect(find.text('Endpoint: wss://192.168.1.20:7000/ws'), findsOneWidget);
      expect(find.textContaining('fail-closed'), findsOneWidget);

      await _tapButton(tester, 'Connect');

      expect(client.connectAttempts, hasLength(1));
      final attempt = client.connectAttempts.single;
      expect(attempt.host, '192.168.1.20');
      expect(attempt.port, 7000);
      expect(attempt.scheme, 'ws'); // raw form value; daemon side upgrades
      expect(attempt.authToken, 'tok-lan');
    });

    testWidgets('invalid empty host blocks connect and shows field error',
        (tester) async {
      final client = _mockClient();
      addTearDown(client.dispose);

      await _pumpScreen(tester, client);
      await _enterField(tester, 'Auth token', 'tok-1');
      await _enterField(tester, 'Host', '');
      await _tapButton(tester, 'Connect');

      expect(client.connectAttempts, isEmpty);
      expect(find.text('Host is required.'), findsOneWidget);
    });

    testWidgets('connect failure shows safe banner and clears busy spinner',
        (tester) async {
      final client = _mockClient();
      addTearDown(client.dispose);

      client.connectError = const DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: 'dial wss://u:raw-secret@host:6121 failed',
      );
      await _pumpScreen(tester, client);

      await _enterField(tester, 'Auth token', 'tok-9');
      await _tapButton(tester, 'Connect');

      expect(client.connectAttempts, hasLength(1));
      expect(
        find.text(
            'Could not reach the daemon. Check the host and port, then retry.'),
        findsOneWidget,
      );
      expect(find.textContaining('raw-secret'), findsNothing);
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(
        tester.widget<FilledButton>(find.byType(FilledButton)).onPressed,
        isNotNull,
      );
    });
  });

  group('ConnectionsScreen reconnect/refresh actions', () {
    testWidgets('tap Disconnect records the call and returns to disconnected',
        (tester) async {
      final client = _mockClient();
      addTearDown(client.dispose);

      client.emit(const DaemonStatus(
        state: DaemonConnectionState.connected,
        host: 'gamma-host',
      ));
      await _pumpScreen(tester, client);

      expect(find.text('gamma-host'), findsOneWidget);
      await _tapButton(tester, 'Disconnect');

      expect(client.disconnectCalls, 1);
      expect(client.connectAttempts, isEmpty);
      expect(find.text('disconnected'), findsOneWidget);
      expect(find.text('connected'), findsNothing);
      expect(find.text('gamma-host'), findsNothing);
      expect(_cardTextCount(tester), 2);
    });

    testWidgets('Detect from daemon button is rendered and enabled',
        (tester) async {
      final client = _mockClient();
      addTearDown(client.dispose);

      await _pumpScreen(tester, client);

      expect(
        find.widgetWithText(OutlinedButton, 'Detect from daemon'),
        findsOneWidget,
      );
      expect(
        tester
            .widget<OutlinedButton>(
                find.widgetWithText(OutlinedButton, 'Detect from daemon'))
            .onPressed,
        isNotNull,
      );
    });
  });
}
