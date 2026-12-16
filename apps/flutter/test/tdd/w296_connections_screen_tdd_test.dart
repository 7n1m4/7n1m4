// SPDX-License-Identifier: MIT

// Branch-targeted tests for ConnectionsScreen (line 37):
// `if (status.host != null) Text(status.host!)` — both sides, plus the
// host x error matrix, live status transitions, and the Connect/Disconnect
// callbacks wired through to ConnectionSettingsScreen.
//
// The "Detect from daemon" button is asserted present/enabled but never
// tapped: its default discover() seam reads the Linux gateway over D-Bus,
// which these offline tests must not touch.

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/connections/connections_screen.dart';

import '../support/fakes.dart';

/// Status-emitting client double (FakeChatClient.emitStatus drops host and
/// error, so this one carries the full DaemonStatus and records the
/// connect/disconnect callbacks the screen wires to the settings form).
class _StatusClient extends DaemonClient {
  _StatusClient([
    DaemonStatus initial =
        const DaemonStatus(state: DaemonConnectionState.disconnected),
  ])  : _current = initial,
        super(transportFactory: () => throw StateError('no transport'));

  final StreamController<DaemonStatus> _status =
      StreamController<DaemonStatus>.broadcast();
  DaemonStatus _current;

  final List<ConnectionSettings> connectAttempts = <ConnectionSettings>[];
  int disconnectCalls = 0;

  /// When set, connect() throws this after recording the attempt.
  Object? connectError;

  /// When set, disconnect() throws this after recording the call.
  Object? disconnectError;

  /// When set, connect() waits on this gate before returning (busy state).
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
    // Mirrors DaemonClient._emit: the host appears with the attempt.
    emit(DaemonStatus(
      state: DaemonConnectionState.connecting,
      host: settings.host,
    ));
    final gate = connectGate;
    if (gate != null) await gate.future;
    final error = connectError;
    if (error != null) throw error;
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

/// Text widgets inside the status Card: title, state, [host], [error].
int _cardTextCount(WidgetTester tester) => tester
    .widgetList(find.descendant(
      of: find.byType(Card),
      matching: find.byType(Text),
    ))
    .length;

Future<void> _enterField(
  WidgetTester tester,
  String label,
  String value,
) async {
  await tester.enterText(find.widgetWithText(TextFormField, label), value);
  await tester.pump();
}

Future<void> _tapButton(WidgetTester tester, String label) async {
  await tester.tap(find.text(label));
  await tester.pumpAndSettle();
}

void main() {
  group('line 37 host branch (initial snapshot)', () {
    testWidgets('null host renders no host line (2 card texts)',
        (tester) async {
      final client = ErrorStatusClient(
        const DaemonStatus(state: DaemonConnectionState.disconnected),
      );
      await _pumpScreen(tester, client);

      expect(find.text('Gateway status'), findsOneWidget);
      expect(find.text('disconnected'), findsOneWidget);
      expect(find.text('null'), findsNothing);
      expect(_cardTextCount(tester), 2);
      // Settings form below the card is present and idle-enabled.
      expect(find.text('Connection settings'), findsOneWidget);
      expect(find.text('Detect from daemon'), findsOneWidget);
      expect(find.text('Connect'), findsOneWidget);
      expect(find.text('Disconnect'), findsOneWidget);
      expect(
        tester
            .widget<OutlinedButton>(
                find.widgetWithText(OutlinedButton, 'Detect from daemon'))
            .onPressed,
        isNotNull,
      );
    });

    testWidgets('non-null host renders the host line below the state',
        (tester) async {
      final client = ErrorStatusClient(
        const DaemonStatus(
          state: DaemonConnectionState.connected,
          host: 'daemon-box.local',
        ),
      );
      await _pumpScreen(tester, client);

      expect(find.text('connected'), findsOneWidget);
      expect(find.text('daemon-box.local'), findsOneWidget);
      expect(_cardTextCount(tester), 3);
      final stateBottom =
          tester.getBottomLeft(find.text('connected')).dy;
      final hostTop =
          tester.getTopLeft(find.text('daemon-box.local')).dy;
      expect(hostTop, greaterThanOrEqualTo(stateBottom));
    });

    testWidgets('empty-string host still takes the non-null branch',
        (tester) async {
      final client = ErrorStatusClient(
        const DaemonStatus(
          state: DaemonConnectionState.connecting,
          host: '',
        ),
      );
      await _pumpScreen(tester, client);

      expect(find.text('connecting'), findsOneWidget);
      // The branch keys on null, not emptiness: an empty Text is built.
      expect(
        find.descendant(of: find.byType(Card), matching: find.text('')),
        findsOneWidget,
      );
      expect(_cardTextCount(tester), 3);
    });

    testWidgets('null host with error shows safe message, no host line',
        (tester) async {
      final client = ErrorStatusClient(
        const DaemonStatus(
          state: DaemonConnectionState.failed,
          error: DaemonClientException(
            kind: DaemonFailureKind.rpc,
            code: 'auth_rejected',
            message: 'wss://user:secret-token@10.0.0.5:6121/ws',
          ),
        ),
      );
      await _pumpScreen(tester, client);

      expect(find.text('failed'), findsOneWidget);
      // code auth_rejected wins over kind rpc in userSafeConnectionError.
      expect(
        find.text(
            'The daemon rejected the connection. Check the auth token.'),
        findsOneWidget,
      );
      expect(find.textContaining('secret-token'), findsNothing);
      expect(find.textContaining('10.0.0.5'), findsNothing);
      expect(_cardTextCount(tester), 3);
    });
  });

  group('line 37 host branch (live stream transitions)', () {
    testWidgets('null -> host -> null -> failed+host+err -> cleared',
        (tester) async {
      final client = _StatusClient();
      addTearDown(client.dispose);
      await _pumpScreen(tester, client);

      // Start: disconnected, host null.
      expect(find.text('disconnected'), findsOneWidget);
      expect(_cardTextCount(tester), 2);

      // Host appears with the connected transition.
      client.emit(const DaemonStatus(
        state: DaemonConnectionState.connected,
        host: 'alpha-host',
      ));
      await tester.pumpAndSettle();
      expect(find.text('connected'), findsOneWidget);
      expect(find.text('disconnected'), findsNothing);
      expect(find.text('alpha-host'), findsOneWidget);
      expect(_cardTextCount(tester), 3);

      // Host clears again while staying connected.
      client.emit(const DaemonStatus(
        state: DaemonConnectionState.connected,
      ));
      await tester.pumpAndSettle();
      expect(find.text('connected'), findsOneWidget);
      expect(find.text('alpha-host'), findsNothing);
      expect(_cardTextCount(tester), 2);

      // Failed with a host and a (secret-carrying) transport error:
      // host line and sanitized error both render.
      client.emit(const DaemonStatus(
        state: DaemonConnectionState.failed,
        host: 'beta-host',
        error: DaemonClientException(
          kind: DaemonFailureKind.transport,
          message: 'wss://u:raw-secret@beta-host:6121',
        ),
      ));
      await tester.pumpAndSettle();
      expect(find.text('failed'), findsOneWidget);
      expect(find.text('beta-host'), findsOneWidget);
      expect(
        find.text(
            'Could not reach the daemon. Check the host and port, '
            'then retry.'),
        findsOneWidget,
      );
      expect(find.textContaining('raw-secret'), findsNothing);
      expect(_cardTextCount(tester), 4);

      // Back to idle: every transient line clears.
      client.emit(const DaemonStatus(
        state: DaemonConnectionState.disconnected,
      ));
      await tester.pumpAndSettle();
      expect(find.text('disconnected'), findsOneWidget);
      expect(find.text('failed'), findsNothing);
      expect(find.text('beta-host'), findsNothing);
      expect(find.textContaining('Could not reach'), findsNothing);
      expect(_cardTextCount(tester), 2);
    });

    testWidgets('every connection state renders its name plus host line',
        (tester) async {
      final client = _StatusClient();
      addTearDown(client.dispose);
      await _pumpScreen(tester, client);

      for (final state in DaemonConnectionState.values) {
        client.emit(DaemonStatus(state: state, host: 'h-${state.name}'));
        await tester.pumpAndSettle();
        expect(find.text(state.name), findsOneWidget, reason: state.name);
        expect(find.text('h-${state.name}'), findsOneWidget,
            reason: state.name);
        expect(_cardTextCount(tester), 3, reason: state.name);
      }
    });
  });

  group('Connect callback wiring', () {
    testWidgets('tap records attempt with defaults plus typed token',
        (tester) async {
      final client = _StatusClient();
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
      // The fake mirrors _emit: connecting status carries the host,
      // which the card now renders (line 37, non-null side).
      expect(find.text('connecting'), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(Card),
          matching: find.text(ConnectionSettings.defaultHost),
        ),
        findsOneWidget,
      );
      expect(client.disconnectCalls, 0);
    });

    testWidgets('typed non-loopback host/port upgrades helper to wss',
        (tester) async {
      final client = _StatusClient();
      addTearDown(client.dispose);
      await _pumpScreen(tester, client);

      await _enterField(tester, 'Host', '192.168.1.20');
      await _enterField(tester, 'Port', '7000');
      await _enterField(tester, 'Auth token', 'tok-2');
      await tester.pumpAndSettle();

      // Fail-closed: ws:// beyond loopback derives a wss:// endpoint.
      expect(find.text('Endpoint: wss://192.168.1.20:7000/ws'),
          findsOneWidget);
      expect(find.textContaining('fail-closed'), findsOneWidget);

      await _tapButton(tester, 'Connect');

      expect(client.connectAttempts, hasLength(1));
      final attempt = client.connectAttempts.single;
      expect(attempt.host, '192.168.1.20');
      expect(attempt.port, 7000);
      expect(attempt.scheme, 'ws');
      expect(attempt.authToken, 'tok-2');
      expect(
        find.descendant(
          of: find.byType(Card),
          matching: find.text('192.168.1.20'),
        ),
        findsOneWidget,
      );
    });

    testWidgets('invalid form blocks connect and shows the field error',
        (tester) async {
      final client = _StatusClient();
      addTearDown(client.dispose);
      await _pumpScreen(tester, client);

      await _enterField(tester, 'Auth token', 'tok-1');
      await _enterField(tester, 'Host', '');
      await _tapButton(tester, 'Connect');

      expect(client.connectAttempts, isEmpty);
      expect(find.text('Host is required.'), findsOneWidget);
      expect(client.disconnectCalls, 0);
    });

    testWidgets('connect failure shows safe banner, clears busy spinner',
        (tester) async {
      final client = _StatusClient()
        ..connectError = const DaemonClientException(
          kind: DaemonFailureKind.transport,
          message: 'dial wss://u:raw-secret@host:6121 failed',
        );
      addTearDown(client.dispose);
      await _pumpScreen(tester, client);

      await _enterField(tester, 'Auth token', 'tok-9');
      await _tapButton(tester, 'Connect');

      expect(client.connectAttempts, hasLength(1));
      expect(
        find.text(
            'Could not reach the daemon. Check the host and port, '
            'then retry.'),
        findsOneWidget,
      );
      expect(find.textContaining('raw-secret'), findsNothing);
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(
        tester
            .widget<FilledButton>(find.byType(FilledButton))
            .onPressed,
        isNotNull,
      );
    });

    testWidgets('busy connect spins and disables buttons until it settles',
        (tester) async {
      final client = _StatusClient();
      final gate = Completer<void>();
      client.connectGate = gate;
      addTearDown(client.dispose);
      addTearDown(() {
        if (!gate.isCompleted) gate.complete();
      });
      await _pumpScreen(tester, client);

      await _enterField(tester, 'Auth token', 'tok-busy');
      await tester.tap(find.text('Connect'));
      await tester.pump();

      expect(find.byType(CircularProgressIndicator), findsOneWidget);
      expect(
        tester.widget<FilledButton>(find.byType(FilledButton)).onPressed,
        isNull,
      );
      expect(
        tester
            .widget<OutlinedButton>(
                find.widgetWithText(OutlinedButton, 'Disconnect'))
            .onPressed,
        isNull,
      );
      expect(client.connectAttempts, hasLength(1));

      gate.complete();
      await tester.pumpAndSettle();

      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.text('Connect'), findsOneWidget);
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
  });

  group('Disconnect callback wiring', () {
    testWidgets('tap records the call and status returns to disconnected',
        (tester) async {
      final client = _StatusClient(const DaemonStatus(
        state: DaemonConnectionState.connected,
        host: 'gamma-host',
      ));
      addTearDown(client.dispose);
      await _pumpScreen(tester, client);

      expect(find.text('gamma-host'), findsOneWidget);
      await _tapButton(tester, 'Disconnect');

      expect(client.disconnectCalls, 1);
      expect(client.connectAttempts, isEmpty);
      expect(find.text('disconnected'), findsOneWidget);
      expect(find.text('connected'), findsNothing);
      // Host cleared with the settings, back to the null branch.
      expect(find.text('gamma-host'), findsNothing);
      expect(_cardTextCount(tester), 2);
    });

    testWidgets('disconnect failure shows safe banner, clears spinner',
        (tester) async {
      final client = _StatusClient()
        ..disconnectError = const DaemonClientException(
          kind: DaemonFailureKind.auth,
          message: 'reject secret-token-123',
        );
      addTearDown(client.dispose);
      await _pumpScreen(tester, client);

      await _tapButton(tester, 'Disconnect');

      expect(client.disconnectCalls, 1);
      expect(
        find.text(
            'The daemon rejected the connection. Check the auth token.'),
        findsOneWidget,
      );
      expect(find.textContaining('secret-token-123'), findsNothing);
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(
        tester
            .widget<OutlinedButton>(
                find.widgetWithText(OutlinedButton, 'Disconnect'))
            .onPressed,
        isNotNull,
      );
    });
  });
}
