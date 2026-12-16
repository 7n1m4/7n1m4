// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:anima_control/daemon_client/transport.dart';
import 'package:flutter_test/flutter_test.dart';

/// In-test fake implementing [DaemonTransport] exactly as specified in
/// transport.dart: it records the endpoint given to connect, every frame
/// given to send, and close/dispose calls, and exposes its inbound streams
/// so tests can drive messages/errors in a deterministic order.
class RecordingTransport implements DaemonTransport {
  final StreamController<String> _messages =
      StreamController<String>.broadcast();
  final StreamController<Object> _errors =
      StreamController<Object>.broadcast();

  Uri? connectedEndpoint;
  int connectCount = 0;
  final List<String> sent = <String>[];
  int closeCount = 0;
  int disposeCount = 0;
  bool _connected = false;
  bool _disposed = false;

  bool get isDisposed => _disposed;

  @override
  Stream<String> get messages => _messages.stream;

  @override
  Stream<Object> get errors => _errors.stream;

  @override
  bool get isConnected => _connected;

  @override
  Future<void> connect(Uri endpoint) async {
    connectCount++;
    connectedEndpoint = endpoint;
    _connected = true;
  }

  @override
  void send(String frame) {
    sent.add(frame);
  }

  @override
  Future<void> close() async {
    closeCount++;
    _connected = false;
  }

  @override
  void dispose() {
    disposeCount++;
    _disposed = true;
    _connected = false;
    _messages.close();
    _errors.close();
  }

  /// Test driver: deliver an inbound text frame on [messages].
  void receive(String frame) => _messages.add(frame);

  /// Test driver: deliver a sentinel/error on [errors].
  void fail(Object error) => _errors.add(error);
}

void main() {
  final transports = <RecordingTransport>[];

  RecordingTransport makeTransport() {
    final transport = RecordingTransport();
    transports.add(transport);
    return transport;
  }

  tearDown(() {
    for (final transport in transports) {
      transport.dispose();
    }
    transports.clear();
  });

  group('TransportClosed', () {
    // ignore: prefer_const_constructors
    TransportClosed fresh() => TransportClosed();

    test('const instances are canonical, equal, and share a hashCode', () {
      const a = TransportClosed();
      const b = TransportClosed();

      expect(identical(a, b), isTrue);
      expect(a == b, isTrue);
      expect(a.hashCode, b.hashCode);
      expect(a.runtimeType, TransportClosed);
    });

    test('non-const instances use identity equality and stable hashCode', () {
      final a = fresh();
      final other = fresh();

      expect(identical(a, a), isTrue);
      expect(a == a, isTrue);
      expect(a == other, isFalse);
      expect(identical(a, other), isFalse);
      // Identity hashCode is stable for a given live instance.
      expect(a.hashCode, a.hashCode);
      expect(a, isA<TransportClosed>());
      expect(a.runtimeType, TransportClosed);
    });

    test('toString is the default Object toString for the class', () {
      expect(
        const TransportClosed().toString(),
        "Instance of 'TransportClosed'",
      );
      expect(fresh().toString(), "Instance of 'TransportClosed'");
    });
  });

  group('DaemonTransport contract (RecordingTransport fake)', () {
    test('connect records the exact endpoint and flips isConnected', () async {
      final transport = makeTransport();
      final endpoint = Uri.parse('ws://127.0.0.1:6121/ws?token=abc123');

      expect(transport.isConnected, isFalse);
      expect(transport.connectedEndpoint, isNull);
      expect(transport.connectCount, 0);

      await transport.connect(endpoint);

      expect(transport.connectCount, 1);
      expect(transport.connectedEndpoint, endpoint);
      expect(
        transport.connectedEndpoint.toString(),
        'ws://127.0.0.1:6121/ws?token=abc123',
      );
      expect(transport.connectedEndpoint!.scheme, 'ws');
      expect(transport.connectedEndpoint!.host, '127.0.0.1');
      expect(transport.connectedEndpoint!.port, 6121);
      expect(transport.connectedEndpoint!.path, '/ws');
      expect(transport.connectedEndpoint!.query, 'token=abc123');
      expect(transport.isConnected, isTrue);
    });

    test('send forwards each exact frame in order', () {
      final transport = makeTransport();

      transport.send('{"jsonrpc":"2.0","method":"ping","id":1}');
      transport.send('');
      transport.send('héllo\nworld');

      expect(transport.sent, <String>[
        '{"jsonrpc":"2.0","method":"ping","id":1}',
        '',
        'héllo\nworld',
      ]);
    });

    test('close is recorded and drops isConnected', () async {
      final transport = makeTransport();
      await transport.connect(Uri.parse('ws://localhost:6121/'));

      expect(transport.isConnected, isTrue);
      expect(transport.closeCount, 0);

      await transport.close();

      expect(transport.closeCount, 1);
      expect(transport.isConnected, isFalse);

      await transport.close();

      expect(transport.closeCount, 2);
      expect(transport.isConnected, isFalse);
    });

    test('dispose is recorded and closes messages and errors streams',
        () async {
      final transport = makeTransport();
      final messagesDone = Completer<void>();
      final errorsDone = Completer<void>();
      final messageSub =
          transport.messages.listen((_) {}, onDone: messagesDone.complete);
      final errorSub =
          transport.errors.listen((_) {}, onDone: errorsDone.complete);
      addTearDown(messageSub.cancel);
      addTearDown(errorSub.cancel);

      expect(transport.disposeCount, 0);
      expect(transport.isDisposed, isFalse);

      transport.dispose();

      expect(transport.disposeCount, 1);
      expect(transport.isDisposed, isTrue);
      await messagesDone.future;
      await errorsDone.future;
    });

    test('messages emits exact strings in order then closes on dispose',
        () async {
      final transport = makeTransport();
      final received = <String>[];
      final done = Completer<void>();
      final sub = transport.messages.listen(
        received.add,
        onDone: done.complete,
      );
      addTearDown(sub.cancel);

      transport.receive('first');
      transport.receive('{"delta":"hi"}');
      transport.receive('third');

      transport.dispose();
      await done.future;

      expect(received, <String>['first', '{"delta":"hi"}', 'third']);
    });

    test('errors emits a TransportClosed sentinel in order then closes',
        () async {
      final transport = makeTransport();
      final received = <Object>[];
      final done = Completer<void>();
      final sub = transport.errors.listen(
        received.add,
        onDone: done.complete,
      );
      addTearDown(sub.cancel);
      const sentinel = TransportClosed();

      transport.fail(const TransportClosed());
      transport.fail('socket boom');
      transport.fail(sentinel);

      transport.dispose();
      await done.future;

      expect(received.length, 3);
      expect(received[0], isA<TransportClosed>());
      expect(received[0].toString(), "Instance of 'TransportClosed'");
      expect(received[1], 'socket boom');
      expect(received[2], same(sentinel));
      expect(received[2], isA<TransportClosed>());
    });

    test('factory typedefs produce the injected transport', () {
      final transport = makeTransport();

      // ignore: prefer_function_declarations_over_variables
      final DaemonTransportFactory factory = () => transport;
      expect(factory(), same(transport));

      // ignore: prefer_function_declarations_over_variables
      final CaAwareDaemonTransportFactory caFactory =
          ({String? caCertPath}) => transport;
      expect(caFactory(caCertPath: '/tmp/ca.pem'), same(transport));
      expect(caFactory(), same(transport));
    });

    test('a second fake instance has fully independent state and streams',
        () async {
      final first = makeTransport();
      final second = makeTransport();

      final firstReceived = <String>[];
      final secondReceived = <String>[];
      final secondDone = Completer<void>();
      final firstSub = first.messages.listen(firstReceived.add);
      final secondSub = second.messages.listen(
        secondReceived.add,
        onDone: secondDone.complete,
      );
      addTearDown(firstSub.cancel);
      addTearDown(secondSub.cancel);

      final endpointA = Uri.parse('ws://host-a:1111/a');
      final endpointB = Uri.parse('wss://host-b:2222/b');
      await first.connect(endpointA);
      first.send('only-for-first');
      first.receive('frame-for-first');

      expect(first.connectedEndpoint, endpointA);
      expect(first.sent, <String>['only-for-first']);
      expect(first.isConnected, isTrue);

      expect(second.connectCount, 0);
      expect(second.connectedEndpoint, isNull);
      expect(second.sent, isEmpty);
      expect(second.isConnected, isFalse);
      expect(secondReceived, isEmpty);

      await second.connect(endpointB);
      second.send('only-for-second');
      second.receive('frame-for-second');
      await second.close();

      expect(second.connectedEndpoint, endpointB);
      expect(second.sent, <String>['only-for-second']);
      expect(second.isConnected, isFalse);
      expect(second.closeCount, 1);

      // First is untouched by second's connect/send/close.
      expect(first.connectedEndpoint, endpointA);
      expect(first.sent, <String>['only-for-first']);
      expect(first.isConnected, isTrue);
      expect(first.closeCount, 0);

      // Disposing first closes only first's stream, never second's.
      first.dispose();
      expect(first.isDisposed, isTrue);
      expect(second.isDisposed, isFalse);
      expect(secondDone.isCompleted, isFalse);

      second.receive('still-open');
      second.dispose();
      await secondDone.future;

      expect(firstReceived, <String>['frame-for-first']);
      expect(secondReceived, <String>['frame-for-second', 'still-open']);
    });
  });
}

