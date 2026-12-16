// SPDX-License-Identifier: MIT

// Deterministic edge-case coverage for daemon_client/transport.dart:
// TransportClosed sentinel equality, DaemonTransportFactory / CaAwareDaemonTransportFactory
// typedefs, and a minimal in-memory DaemonTransport implementation exercising
// connect/send/stream/close/dispose plus send-before-connect / after-close guards
// and close idempotence. No socket, no daemon, no wall-clock waits.

import 'dart:async';

import 'package:anima_control/daemon_client/transport.dart';
import 'package:flutter_test/flutter_test.dart';

final Uri _endpoint = Uri.parse('ws://127.0.0.1:6121/ws');

/// Minimal in-memory DaemonTransport implementing the exact public API.
class _MemoryTransport implements DaemonTransport {
  _MemoryTransport({this.connectError});

  final Object? connectError;
  final StreamController<String> _messages = StreamController<String>.broadcast();
  final StreamController<Object> _errors = StreamController<Object>.broadcast();
  final List<String> sent = <String>[];
  int connectCalls = 0;
  int closeCalls = 0;
  bool disposed = false;

  bool _connected = false;

  @override
  Stream<String> get messages => _messages.stream;

  @override
  Stream<Object> get errors => _errors.stream;

  @override
  bool get isConnected => _connected;

  @override
  Future<void> connect(Uri endpoint) async {
    connectCalls += 1;
    if (connectError != null) {
      throw connectError!;
    }
    _connected = true;
  }

  @override
  void send(String frame) {
    if (!_connected) {
      throw StateError('MemoryTransport.send called while not connected.');
    }
    sent.add(frame);
  }

  @override
  Future<void> close() async {
    closeCalls += 1;
    _connected = false;
  }

  @override
  void dispose() {
    disposed = true;
    _messages.close();
    _errors.close();
  }

  void receive(String frame) => _messages.add(frame);

  void fail(Object error) => _errors.add(error);
}

Matcher _sendGuard() => throwsA(isA<StateError>());

void main() {
  group('TransportClosed', () {
    test('is a const sentinel with value equality', () {
      expect(const TransportClosed(), const TransportClosed());
      expect(const TransportClosed().hashCode, const TransportClosed().hashCode);
    });

    test('isInstanceOf matcher matches TransportClosed', () {
      expect(const TransportClosed(), isA<TransportClosed>());
    });
  });

  group('DaemonTransportFactory typedef', () {
    test('returns a DaemonTransport', () {
      DaemonTransport factory() => _MemoryTransport();
      final transport = factory();
      expect(transport, isA<DaemonTransport>());
      expect(transport.isConnected, isFalse);
    });
  });

  group('CaAwareDaemonTransportFactory typedef', () {
    test('receives the optional caCertPath named argument', () {
      final capture = <String?>[];
      DaemonTransport transportFactory({String? caCertPath}) {
        capture.add(caCertPath);
        return _MemoryTransport();
      }
      final CaAwareDaemonTransportFactory factory = transportFactory;
      factory(caCertPath: '/tmp/ca.pem');
      factory();
      expect(capture, <String?>['/tmp/ca.pem', null]);
    });
  });

  group('DaemonTransport in-memory contract', () {
    test('starts disconnected and connect flips isConnected', () async {
      final transport = _MemoryTransport();
      expect(transport.isConnected, isFalse);
      await transport.connect(_endpoint);
      expect(transport.isConnected, isTrue);
      expect(transport.connectCalls, 1);
    });

    test('connect error propagates and leaves isConnected false', () async {
      final transport = _MemoryTransport(connectError: StateError('boom'));
      expect(() => transport.connect(_endpoint), throwsA(isA<StateError>()));
      expect(transport.isConnected, isFalse);
    });

    test('send before connect throws StateError', () {
      final transport = _MemoryTransport();
      expect(() => transport.send('{"action":"ping"}'), _sendGuard());
      expect(transport.sent, isEmpty);
    });

    test('send after close throws StateError', () async {
      final transport = _MemoryTransport();
      await transport.connect(_endpoint);
      await transport.close();
      expect(() => transport.send('{"action":"ping"}'), _sendGuard());
    });

    test('send records the frame verbatim when connected', () async {
      final transport = _MemoryTransport();
      await transport.connect(_endpoint);
      const frame = '{"action":"chat.send","seq":1}';
      transport.send(frame);
      expect(transport.sent, <String>[frame]);
    });

    test('messages stream delivers pushed frames', () async {
      final transport = _MemoryTransport();
      await transport.connect(_endpoint);
      final matcher = expectLater(
        transport.messages,
        emitsInOrder(<String>['one', 'two']),
      );
      transport.receive('one');
      transport.receive('two');
      await matcher;
    });

    test('errors stream delivers pushed errors', () async {
      final transport = _MemoryTransport();
      final matcher = expectLater(
        transport.errors,
        emitsInOrder(<Object>[isA<StateError>()]),
      );
      transport.fail(StateError('pipe broke'));
      await matcher;
    });

    test('close is idempotent', () async {
      final transport = _MemoryTransport();
      await transport.connect(_endpoint);
      await transport.close();
      await transport.close();
      expect(transport.closeCalls, 2);
      expect(transport.isConnected, isFalse);
    });

    test('dispose closes controllers and marks disposed', () async {
      final transport = _MemoryTransport();
      await transport.connect(_endpoint);
      transport.dispose();
      expect(transport.disposed, isTrue);
    });
  });
}
