// SPDX-License-Identifier: MIT

// Deterministic edge-case coverage for daemon_client/direct_websocket_transport.dart:
// DirectWebSocketTransport (constructor defaults, connect/send/close/isConnected,
// messages stream) against a local loopback HttpServer (ws://), plus the pure
// gatewaySecurityContext CA builder and GatewayCaException. No external network,
// no daemon, no wall-clock waits beyond the local handshake.

import 'dart:async';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/direct_websocket_transport.dart';

/// Binds a loopback `ws://` acceptor on an ephemeral port.
/// Returns [uri] for the client and [accepted] which completes once a client
/// upgrades the socket.
Future<({Uri uri, Future<void> accepted})> bindWsAcceptor() async {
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
  );
}

/// Binds a loopback `ws://` acceptor on an ephemeral port that echoes every
/// received text frame back to the client. Returns the client endpoint URI.
Future<Uri> bindWsEchoAcceptor() async {
  final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
  server.listen((request) async {
    final socket = await WebSocketTransformer.upgrade(request);
    socket.listen(socket.add, onDone: socket.close);
  });
  return Uri.parse('ws://127.0.0.1:${server.port}/ws');
}

void main() {
  group('GatewayCaException', () {
    test('is a const Exception carrying its message with value equality', () {
      const a = GatewayCaException('ca problem');
      const b = GatewayCaException('ca problem');
      const c = GatewayCaException('other');

      expect(a.message, 'ca problem');
      expect(a.toString(), 'ca problem');
      expect(a, b);
      expect(a, isNot(equals(c)));
      expect(a, isA<Exception>());
    });
  });

  group('gatewaySecurityContext', () {
    test('returns null for null or whitespace-only CA path', () {
      expect(gatewaySecurityContext(null), isNull);
      expect(gatewaySecurityContext('  '), isNull);
      expect(gatewaySecurityContext('\t'), isNull);
    });

    test('throws GatewayCaException for a missing CA file', () {
      final missing =
          '${Directory.systemTemp.path}/no-such-anima-ca.pem';
      expect(
        () => gatewaySecurityContext(missing),
        throwsA(isA<GatewayCaException>()),
      );
    });
  });

  group('DirectWebSocketTransport', () {
    test('starts disconnected with no CA path by default', () {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      expect(transport.isConnected, isFalse);
      expect(transport.caCertPath, isNull);
    });

    test('connects to a local ws:// endpoint and flips isConnected', () async {
      final acceptor = await bindWsAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      await transport.connect(acceptor.uri);
      await acceptor.accepted;
      expect(transport.isConnected, isTrue);
    });

    test('send delivers a text frame to the server over ws://', () async {
      final uri = await bindWsEchoAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      await transport.connect(uri);
      const frame = '{"action":"chat.send","seq":1}';
      transport.send(frame);

      await expectLater(
        transport.messages,
        emits(frame),
      );
    });

    test('send before connect throws StateError', () {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      expect(
        () => transport.send('{"action":"ping"}'),
        throwsA(isA<StateError>()),
      );
    });

    test('send after close throws StateError', () async {
      final acceptor = await bindWsAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      await transport.connect(acceptor.uri);
      await acceptor.accepted;
      await transport.close();

      expect(
        () => transport.send('{"action":"ping"}'),
        throwsA(isA<StateError>()),
      );
    });

    test('close is idempotent and leaves the transport disconnected', () async {
      final acceptor = await bindWsAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      await transport.connect(acceptor.uri);
      await acceptor.accepted;
      await transport.close();
      await transport.close(); // must not throw

      expect(transport.isConnected, isFalse);
    });

    test('messages stream delivers frames sent by the server', () async {
      final uri = await bindWsEchoAcceptor();
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      await transport.connect(uri);
      transport.send('{"type":"ping"}');
      await expectLater(transport.messages, emits('{"type":"ping"}'));
    });
  });
}
