// SPDX-License-Identifier: GPL-3.0-or-later

// Narrow regression tests for DirectWebSocketTransport's `isConnected` flag.
// A local HTTP server stands in for the gateway: the upgrade can be held back
// so the test observes the exact moment the WebSocket handshake succeeds.

import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:web_socket_channel/web_socket_channel.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/direct_websocket_transport.dart';
import 'package:anima_control/features/connections/connections_screen.dart';
import 'package:anima_control/ui/status_bits.dart';

import 'support/fakes.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

Future<Uri> _endpoint(HttpServer server) async =>
    Uri.parse('ws://127.0.0.1:${server.port}/ws');

void main() {
  test('connected is published only after the handshake completes', () async {
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => server.close(force: true));
    final allowUpgrade = Completer<void>();
    server.listen((request) async {
      await allowUpgrade.future;
      final socket = await WebSocketTransformer.upgrade(request);
      socket.listen((_) {}); // drain client frames
    });

    final endpoint = await _endpoint(server);
    final transport = DirectWebSocketTransport();
    addTearDown(transport.dispose);
    final connecting = transport.connect(endpoint);

    await _pump();
    expect(transport.isConnected, isFalse);
    expect(() => transport.send('{}'), throwsA(isA<StateError>()));

    allowUpgrade.complete();
    await connecting;

    expect(transport.isConnected, isTrue);
    transport.send('{"type":"auth","authToken":"tok"}');
  });

  test('a rejected handshake fails connect and stays disconnected', () async {
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => server.close(force: true));
    server.listen((request) {
      request.response
        ..statusCode = HttpStatus.forbidden
        ..close();
    });

    final endpoint = await _endpoint(server);
    final transport = DirectWebSocketTransport();
    addTearDown(transport.dispose);

    await expectLater(
      transport.connect(endpoint),
      throwsA(isA<WebSocketChannelException>()),
    );
    expect(transport.isConnected, isFalse);
    expect(() => transport.send('{}'), throwsA(isA<StateError>()));
  });

  test('Handshake disconnect permits reconnect', () async {
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => server.close(force: true));
    final firstHandshake = Completer<HttpRequest>();
    final received = Completer<String>();
    server.listen((request) async {
      if (!firstHandshake.isCompleted) {
        firstHandshake.complete(request);
        return;
      }
      final socket = await WebSocketTransformer.upgrade(request);
      socket.listen((frame) => received.complete(frame as String));
    });

    final endpoint = await _endpoint(server);
    final transport = DirectWebSocketTransport();
    addTearDown(transport.dispose);

    final first = expectLater(
      transport.connect(endpoint),
      throwsA(isA<WebSocketChannelException>()),
    );
    final request = await firstHandshake.future;
    expect(transport.isConnected, isFalse);

    // Disconnect at the gateway while the upgrade is still pending.
    request.response
      ..persistentConnection = false
      ..statusCode = HttpStatus.serviceUnavailable;
    await request.response.close();
    await first;
    await transport.close();
    expect(transport.isConnected, isFalse);
    expect(() => transport.send('{}'), throwsA(isA<StateError>()));

    await transport.connect(endpoint);
    expect(transport.isConnected, isTrue);
    transport.send('after reconnect');
    expect(await received.future, 'after reconnect');
    await transport.close();
  });

  test('a cancelled late upgrade cannot affect reconnect', () async {
    const limit = Duration(seconds: 2);
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => server.close(force: true));
    final firstRequest = Completer<HttpRequest>();
    final secondRequest = Completer<HttpRequest>();
    server.listen((request) {
      final next = firstRequest.isCompleted ? secondRequest : firstRequest;
      next.complete(request);
    });

    final transport = DirectWebSocketTransport();
    addTearDown(transport.dispose);
    final errors = <Object>[];
    final messages = <String>[];
    final errorSub = transport.errors.listen(errors.add);
    final messageSub = transport.messages.listen(messages.add);
    addTearDown(errorSub.cancel);
    addTearDown(messageSub.cancel);
    final endpoint = await _endpoint(server);
    final first = transport.connect(endpoint);
    final held = await firstRequest.future.timeout(limit);
    await transport.close().timeout(limit);
    expect(transport.isConnected, isFalse);
    expect(() => transport.send('cancelled'), throwsStateError);

    final second = transport.connect(endpoint);
    final replacement = await secondRequest.future.timeout(limit);
    final stale = await WebSocketTransformer.upgrade(held);
    stale.add('stale');
    final drained = stale.drain<void>();
    await first.timeout(limit);
    await drained.timeout(limit);
    expect(transport.isConnected, isFalse);
    expect(() => transport.send('premature'), throwsStateError);
    expect(messages, isEmpty);
    expect(errors, isEmpty);

    final socket = await WebSocketTransformer.upgrade(replacement);
    final frame = socket.first;
    await second.timeout(limit);
    expect(transport.isConnected, isTrue);
    transport.send('replacement');
    expect(await frame.timeout(limit), 'replacement');
    expect(errors, isEmpty);
    await transport.close();
  });

  test('a closed gateway drops connected and signals TransportClosed', () async {
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() async => server.close(force: true));
    final upgraded = Completer<WebSocket>();
    server.listen((request) async {
      final socket = await WebSocketTransformer.upgrade(request);
      socket.listen((_) {});
      upgraded.complete(socket);
    });

    final endpoint = await _endpoint(server);
    final transport = DirectWebSocketTransport();
    addTearDown(transport.dispose);
    await transport.connect(endpoint);
    expect(transport.isConnected, isTrue);

    final closed = transport.errors.first;
    await (await upgraded.future).close();

    expect(await closed.timeout(const Duration(seconds: 2)), isA<TransportClosed>());
    expect(transport.isConnected, isFalse);
  });

  testWidgets('connections screen shows a safe message, never the raw error',
      (tester) async {
    const secret = 'wss://user:secret-token@10.0.0.5:6121/ws?key=abc123';
    final client = ErrorStatusClient(const DaemonStatus(
      state: DaemonConnectionState.failed,
      error: DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: secret,
      ),
    ));

    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: ConnectionsScreen(client: client)),
    ));

    expect(find.textContaining('secret-token'), findsNothing);
    expect(find.textContaining('10.0.0.5'), findsNothing);
    expect(find.textContaining('key=abc123'), findsNothing);
    expect(
      find.text('Could not reach the daemon. Check the host and port, then retry.'),
      findsOneWidget,
    );
  });

  testWidgets('ConnectionBadge exposes an announced, live connection label',
      (tester) async {
    final semanticsHandle = tester.ensureSemantics();
    final client = FakeChatClient();
    addTearDown(client.dispose);

    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: ConnectionBadge(client: client)),
    ));

    void expectAnnounced(String label) {
      final nodes = find.semantics.byLabel(label).evaluate();
      expect(nodes, hasLength(1), reason: 'expected one announced node for "$label"');
      expect(nodes.single.hasFlag(SemanticsFlag.isLiveRegion), isTrue);
    }

    try {
      expectAnnounced('Connection Disconnected');
      expect(find.text('Disconnected'), findsOneWidget);

      client.emitStatus(DaemonConnectionState.connected);
      await tester.pumpAndSettle();

      expectAnnounced('Connection Connected');
      expect(find.text('Connected'), findsOneWidget);
      expect(
        find.semantics.byLabel('Connection Disconnected').evaluate(),
        isEmpty,
      );

      client.emitStatus(DaemonConnectionState.failed);
      await tester.pumpAndSettle();
      expectAnnounced('Connection Failed');
      expect(find.semantics.byLabel('Connection Connected').evaluate(), isEmpty);
    } finally {
      semanticsHandle.dispose();
    }
  });

  testWidgets('ConnectionBadge recovers to Connected after a failed handshake retry',
      (tester) async {
    final semanticsHandle = tester.ensureSemantics();
    final client = FakeChatClient();
    addTearDown(client.dispose);

    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: ConnectionBadge(client: client)),
    ));

    try {
      client.emitStatus(DaemonConnectionState.failed);
      await tester.pumpAndSettle();
      expect(find.text('Failed'), findsOneWidget);
      expect(
        find.semantics.byLabel('Connection Failed').evaluate(),
        hasLength(1),
      );

      client.emitStatus(DaemonConnectionState.connecting);
      await tester.pumpAndSettle();
      expect(find.text('Connecting'), findsOneWidget);
      expect(find.semantics.byLabel('Connection Failed').evaluate(), isEmpty);

      client.emitStatus(DaemonConnectionState.connected);
      await tester.pumpAndSettle();
      expect(find.text('Connected'), findsOneWidget);
      final nodes = find.semantics.byLabel('Connection Connected').evaluate();
      expect(nodes, hasLength(1));
      expect(nodes.single.hasFlag(SemanticsFlag.isLiveRegion), isTrue);
    } finally {
      semanticsHandle.dispose();
    }
  });
}
