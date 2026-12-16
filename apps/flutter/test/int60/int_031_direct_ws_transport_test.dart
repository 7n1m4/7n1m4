// SPDX-License-Identifier: MIT

// Deterministic loopback WebSocket integration tests for
// daemon_client/direct_websocket_transport.dart: DirectWebSocketTransport against
// a real local dart:io HttpServer (InternetAddress.loopbackIPv4, port 0)
// upgraded via WebSocketTransformer. No external network, no daemon, no
// wall-clock waits beyond the local handshake.

import 'dart:async';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:web_socket_channel/web_socket_channel.dart';

import 'package:anima_control/daemon_client/direct_websocket_transport.dart';
import 'package:anima_control/daemon_client/transport.dart';

/// Binds a loopback `ws://` acceptor on an ephemeral port.
/// Returns [uri] for the client, [accepted] which completes once a client
/// upgrades the socket, and [closeServer] to shut the `HttpServer` down.
Future<({
  Uri uri,
  Future<void> accepted,
  Future<void> Function() closeServer,
})> bindWsAcceptor() async {
  final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
  final accepted = Completer<void>();
  server.listen((request) async {
    final socket = await WebSocketTransformer.upgrade(request);
    if (!accepted.isCompleted) accepted.complete();
    socket.listen((_) {}, onDone: () {});
  });
  return (
    uri: Uri.parse('ws://127.0.0.1:${server.port}/ws'),
    accepted: accepted.future,
    closeServer: () => server.close(force: true),
  );
}

/// Binds a loopback `ws://` echo acceptor on an ephemeral port: every text
/// frame received is written back to the client. Returns [uri] and [closeServer]
/// to shut the `HttpServer` down.
Future<({Uri uri, Future<void> Function() closeServer})> bindWsEchoAcceptor()
    async {
  final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
  server.listen((request) async {
    final socket = await WebSocketTransformer.upgrade(request);
    socket.listen(socket.add, onDone: socket.close);
  });
  return (
    uri: Uri.parse('ws://127.0.0.1:${server.port}/ws'),
    closeServer: () => server.close(force: true),
  );
}

/// Binds a loopback `ws://` acceptor that closes the socket immediately after
/// the upgrade, without sending any frame. Returns [uri], [closed] which
/// completes once the server closes its side, and [closeServer].
Future<({
  Uri uri,
  Future<void> closed,
  Future<void> Function() closeServer,
})> bindWsCloseOnConnectAcceptor() async {
  final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
  final closed = Completer<void>();
  server.listen((request) async {
    final socket = await WebSocketTransformer.upgrade(request);
    socket.listen((_) {}, onDone: () {});
    await socket.close();
    if (!closed.isCompleted) closed.complete();
  });
  return (
    uri: Uri.parse('ws://127.0.0.1:${server.port}/ws'),
    closed: closed.future,
    closeServer: () => server.close(force: true),
  );
}

void main() {
  group('DirectWebSocketTransport loopback integration', () {
    test('connect/send/receive roundtrip over ws://', () async {
      final acceptor = await bindWsEchoAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(acceptor.closeServer);
      addTearDown(transport.dispose);

      await transport.connect(acceptor.uri);
      expect(transport.isConnected, isTrue);

      const frame = '{"action":"chat.send","seq":1}';
      transport.send(frame);

      await expectLater(transport.messages, emits(frame));
    });

    test('multi-frame ordering is preserved over ws://', () async {
      final acceptor = await bindWsEchoAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(acceptor.closeServer);
      addTearDown(transport.dispose);

      await transport.connect(acceptor.uri);

      const frames = [
        '{"seq":1}',
        '{"seq":2}',
        '{"seq":3}',
      ];
      for (final frame in frames) {
        transport.send(frame);
      }

      await expectLater(transport.messages, emitsInOrder(frames));
    });

    test('server-initiated close drops connected and signals TransportClosed', () async {
      final acceptor = await bindWsCloseOnConnectAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(acceptor.closeServer);
      addTearDown(transport.dispose);

      // Register the listener before the server closes so the broadcast
      // TransportClosed event is not missed.
      final closedExpected = expectLater(
        transport.errors,
        emits(const TransportClosed()),
      );

      await transport.connect(acceptor.uri);
      await acceptor.closed;
      await closedExpected;

      expect(transport.isConnected, isFalse);
    });

    test('client-initiated close drops connected and clears the channel', () async {
      final acceptor = await bindWsAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(acceptor.closeServer);
      addTearDown(transport.dispose);

      await transport.connect(acceptor.uri);
      await acceptor.accepted;
      expect(transport.isConnected, isTrue);

      await transport.close();

      expect(transport.isConnected, isFalse);
    });

    test('send after close throws StateError', () async {
      final acceptor = await bindWsAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(acceptor.closeServer);
      addTearDown(transport.dispose);

      await transport.connect(acceptor.uri);
      await acceptor.accepted;
      await transport.close();

      expect(
        () => transport.send('{"action":"ping"}'),
        throwsA(isA<StateError>()),
      );
    });

    test('connection refused on an unopened port fails connect', () async {
      final refusing = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
      final port = refusing.port;
      await refusing.close();

      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      expect(
        () => transport.connect(Uri.parse('ws://127.0.0.1:$port/ws')),
        throwsA(isA<WebSocketChannelException>()),
      );
      expect(transport.isConnected, isFalse);
    });

    test('a bad WebSocket URL scheme fails connect', () async {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      expect(
        () => transport.connect(Uri.parse('http://127.0.0.1:9/ws')),
        throwsA(isA<WebSocketChannelException>()),
      );
      expect(transport.isConnected, isFalse);
    });

    test('dispose after close is safe and idempotent', () async {
      final acceptor = await bindWsAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(acceptor.closeServer);

      await transport.connect(acceptor.uri);
      await acceptor.accepted;
      await transport.close();
      transport.dispose();
      transport.dispose(); // must not throw

      expect(transport.isConnected, isFalse);
    });

    test('connect twice replaces the previous channel', () async {
      final first = await bindWsAcceptor();
      final second = await bindWsEchoAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(first.closeServer);
      addTearDown(second.closeServer);
      addTearDown(transport.dispose);

      await transport.connect(first.uri);
      await first.accepted;
      expect(transport.isConnected, isTrue);

      await transport.connect(second.uri);
      expect(transport.isConnected, isTrue);

      // The frame must roundtrip on the new (second) channel, proving the
      // previous channel was detached and replaced.
      transport.send('{"seq":1}');
      await expectLater(transport.messages, emits('{"seq":1}'));
    });
  });
}
