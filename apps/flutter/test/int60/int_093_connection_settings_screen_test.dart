// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for [ConnectionSettingsScreen],
// plus pure value-object coverage of [ConnectionSettings] and the user-safe
// error rendering in [userSafeConnectionError]. No daemon or busctl is
// required: the screen's `discover` seam and `onConnect`/`onDisconnect`
// callbacks are all injected.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/connection/connection_error.dart';
import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/connection/connection_settings_screen.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';

ConnectionSettingsScreen _screen({
  required Future<void> Function(ConnectionSettings) onConnect,
  required Future<void> Function() onDisconnect,
  Future<ConnectionSettings?> Function()? discover,
}) =>
    ConnectionSettingsScreen(
      onConnect: onConnect,
      onDisconnect: onDisconnect,
      discover: discover,
    );

Future<void> pumpScreen(WidgetTester tester,
    {required Future<void> Function(ConnectionSettings) onConnect,
    required Future<void> Function() onDisconnect,
    Future<ConnectionSettings?> Function()? discover}) async {
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: _screen(
          onConnect: onConnect,
          onDisconnect: onDisconnect,
          discover: discover,
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

/// The screen has four TextFormFields in order: host, port, token, caCertPath.
Finder _field(WidgetTester tester, int index) => find.byType(EditableText).at(index);

void main() {
  group('ConnectionSettings value object', () {
    test('isLoopback and effectiveScheme fail-closed beyond loopback', () {
      expect(const ConnectionSettings(host: '127.0.0.1').isLoopback, isTrue);
      expect(const ConnectionSettings(host: 'localhost').isLoopback, isTrue);
      expect(const ConnectionSettings(host: '::1').isLoopback, isTrue);
      expect(const ConnectionSettings(host: '192.168.1.50').isLoopback, isFalse);
      expect(const ConnectionSettings(host: 'example.com').isLoopback, isFalse);

      expect(const ConnectionSettings(host: '127.0.0.1', scheme: 'ws').effectiveScheme, 'ws');
      expect(const ConnectionSettings(host: '192.168.1.50', scheme: 'ws').effectiveScheme, 'wss');
      expect(const ConnectionSettings(host: '192.168.1.50', scheme: 'wss').effectiveScheme, 'wss');
    });

    test('websocketUrl brackets IPv6 and normalizes the path', () {
      expect(
        const ConnectionSettings(host: '127.0.0.1', port: 6121).websocketUrl,
        'ws://127.0.0.1:6121/ws',
      );
      expect(
        const ConnectionSettings(host: '::1', port: 6121, scheme: 'wss').websocketUrl,
        'wss://[::1]:6121/ws',
      );
      expect(
        const ConnectionSettings(host: 'example.com', path: 'ws').websocketUrl,
        'wss://example.com:6121/ws',
      );
      expect(
        const ConnectionSettings(
          host: 'example.com',
          port: 9999,
          scheme: 'wss',
          path: '/v1/gateway',
        ).websocketUrl,
        'wss://example.com:9999/v1/gateway',
      );
    });

    test('validationErrors and isValid', () {
      const bad = ConnectionSettings(
        host: '',
        port: 0,
        scheme: 'http',
        path: '',
        authToken: '',
      );
      expect(
        bad.validationErrors(),
        [
          'Host is required.',
          'Port must be between 1 and 65535.',
          'Scheme must be ws or wss.',
          'Path is required (the gateway serves /ws).',
          'Auth token is required to connect.',
        ],
      );
      expect(bad.isValid, isFalse);

      const good = ConnectionSettings(
        host: 'example.com',
        port: 443,
        scheme: 'wss',
        path: '/ws',
        authToken: 'tok',
      );
      expect(good.validationErrors(), isEmpty);
      expect(good.isValid, isTrue);
    });

    test('deriveExampleUrl and copyWith', () {
      expect(ConnectionSettings.deriveExampleUrl(), 'ws://127.0.0.1:6121/ws');
      expect(
        ConnectionSettings.deriveExampleUrl(host: 'example.com', port: 443, tls: true),
        'wss://example.com:443/ws',
      );

      const original = ConnectionSettings(
        host: 'a',
        port: 1,
        scheme: 'ws',
        path: '/p',
        authToken: 't',
        caCertPath: '/c',
      );
      final copy = original.copyWith(port: 2, authToken: 't2');
      expect(copy.host, 'a');
      expect(copy.port, 2);
      expect(copy.scheme, 'ws');
      expect(copy.path, '/p');
      expect(copy.authToken, 't2');
      expect(copy.caCertPath, '/c');

      expect(original.port, 1);
      expect(original.authToken, 't');
      expect(original.caCertPath, '/c');
    });
  });

  group('ConnectionSettingsScreen widget', () {
    testWidgets('renders defaults, shows derived placeholder, and submits settings on connect',
        (tester) async {
      ConnectionSettings? submitted;
      Future<void> onConnect(ConnectionSettings s) async => submitted = s;

      await pumpScreen(tester, onConnect: onConnect, onDisconnect: () async {});

      expect(find.byType(EditableText), findsNWidgets(4));

      // Derived placeholder endpoint shown next to the host label.
      expect(find.text('Endpoint: ws://127.0.0.1:6121/ws'), findsOneWidget);

      await tester.enterText(_field(tester, 0), 'example.com');
      await tester.enterText(_field(tester, 1), '443');
      await tester.enterText(_field(tester, 2), 'secret-token');
      await tester.enterText(_field(tester, 3), '/tmp/ca.pem');
      await tester.pumpAndSettle();

      await tester.tap(find.text('Connect').first);
      await tester.pumpAndSettle();

      expect(submitted, isNotNull);
      expect(submitted!.host, 'example.com');
      expect(submitted!.port, 443);
      expect(submitted!.scheme, 'ws');
      expect(submitted!.isLoopback, isFalse);
      expect(submitted!.effectiveScheme, 'wss');
      expect(submitted!.authToken, 'secret-token');
      expect(submitted!.caCertPath, '/tmp/ca.pem');
    });

    testWidgets('connect with empty token shows a validation error instead of submitting',
        (tester) async {
      ConnectionSettings? submitted;
      Future<void> onConnect(ConnectionSettings s) async => submitted = s;

      await pumpScreen(tester, onConnect: onConnect, onDisconnect: () async {});

      await tester.enterText(_field(tester, 0), 'example.com');
      await tester.enterText(_field(tester, 2), '');
      await tester.pumpAndSettle();

      await tester.tap(find.text('Connect').first);
      await tester.pumpAndSettle();

      expect(submitted, isNull);
      expect(find.text('Auth token is required to connect.'), findsOneWidget);
    });

    testWidgets('detect adopts endpoint fields from discover and never touches the token',
        (tester) async {
      Future<ConnectionSettings?> discover() async =>
          const ConnectionSettings(host: '10.0.0.9', port: 7777, scheme: 'wss', caCertPath: '/opt/ca.pem');

      await pumpScreen(
        tester,
        onConnect: (_) async {},
        onDisconnect: () async {},
        discover: discover,
      );

      await tester.enterText(_field(tester, 2), 'user-typed-token');
      await tester.pumpAndSettle();

      await tester.tap(find.text('Detect from daemon').first);
      await tester.pumpAndSettle();

      // The discover handler adopted the endpoint fields; the typed token is
      // left intact by discovery.
      expect(find.text('10.0.0.9'), findsOneWidget);
      expect(find.text('7777'), findsOneWidget);
      expect(find.text('/opt/ca.pem'), findsOneWidget);
      expect(find.text('user-typed-token'), findsOneWidget);
    });

    testWidgets('connect transport error renders the user-safe message and clears busy state',
        (tester) async {
      Future<void> onConnect(ConnectionSettings _) async {
        throw const DaemonClientException(
          kind: DaemonFailureKind.transport,
          message: 'dial tcp 10.0.0.9:7777: connect: connection refused',
        );
      }

      await pumpScreen(tester, onConnect: onConnect, onDisconnect: () async {});

      await tester.enterText(_field(tester, 2), 'valid-token');
      await tester.pumpAndSettle();

      await tester.tap(find.text('Connect').first);
      await tester.pumpAndSettle();

      expect(
        find.text('Could not reach the daemon. Check the host and port, then retry.'),
        findsOneWidget,
      );
      // Busy cleared: Connect button is re-enabled.
      expect(find.text('Connect'), findsOneWidget);
    });

    testWidgets('userSafeConnectionError maps auth and unknown errors', (tester) async {
      expect(
        userSafeConnectionError(
          const DaemonClientException(
            kind: DaemonFailureKind.auth,
            message: 'bad token',
            code: 'invalid_token',
          ),
          context: 'connect:',
        ),
        'The daemon rejected the connection. Check the auth token.',
      );

      expect(
        userSafeConnectionError(
          const DaemonClientException(
            kind: DaemonFailureKind.timeout,
            message: 'timed out',
          ),
        ),
        'The daemon did not respond in time. Please retry.',
      );

      // Non-DaemonClientException errors always redact to the generic message.
      expect(
        userSafeConnectionError(Exception('boom secret=hunter2')),
        'Connection failed. Check the daemon and retry.',
      );
    });
  });
}
