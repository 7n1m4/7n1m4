// SPDX-License-Identifier: MIT
//
// W222 direct_websocket_transport.dart TDD (offline slice):
// GatewayCaException.toString (line 20), the connect generation guard (68),
// the wss-without-CA fail-closed throw (73-79), send-before-connect /
// after-close StateError (157-160), close idempotence (166-169) and
// gatewaySecurityContext null/missing/invalid paths (196-213).
//
// Lines 94-99 (the channel-stream callback forwarding String frames and
// reporting binary frames) have no injection seam in this class: reaching
// them requires a real WebSocket handshake, and this slice forbids any
// live socket or loopback server. That callback is already exercised
// over loopback by connection_status_test.dart / daemon_tls_test.dart.
// Everything asserted here is deterministic and network-free: the wss
// fail-closed checks throw before any channel is created, and the
// generation guard returns before the CA check for the same reason.

import 'dart:async';
import 'dart:io';

import 'package:anima_control/daemon_client/direct_websocket_transport.dart';
import 'package:anima_control/daemon_client/transport.dart';
import 'package:flutter_test/flutter_test.dart';

const String _wssNoCaMessage =
    'No CA certificate is configured for wss. Get the daemon CA path '
    'from GetGatewayConfig and retry.';
const String _sendNotConnectedMessage =
    'DirectWebSocketTransport.send called while not connected.';

final Uri _wssEndpoint = Uri.parse('wss://127.0.0.1:6121/ws');
final Uri _wsEndpoint = Uri.parse('ws://127.0.0.1:6121/ws');

Matcher _gatewayCa(String message) => isA<GatewayCaException>().having(
      (e) => e.message,
      'message',
      message,
    );

Matcher _sendStateError() => isA<StateError>().having(
      (e) => e.message,
      'message',
      _sendNotConnectedMessage,
    );

Directory _tempDir() {
  final dir = Directory.systemTemp.createTempSync('w222-ca-');
  addTearDown(() {
    if (dir.existsSync()) dir.deleteSync(recursive: true);
  });
  return dir;
}

void main() {
  group('GatewayCaException', () {
    test('toString returns the message verbatim (line 20)', () {
      const error = GatewayCaException('CA went missing');
      expect(error.message, 'CA went missing');
      expect(error.toString(), 'CA went missing');
    });

    test('toString preserves empty and multiline messages exactly', () {
      expect(const GatewayCaException('').toString(), isEmpty);
      const multiline = GatewayCaException('line one\nline two');
      expect(multiline.toString(), 'line one\nline two');
    });

    test('a thrown instance stringifies to its message', () {
      GatewayCaException? caught;
      try {
        throw const GatewayCaException('boom');
      } on GatewayCaException catch (e) {
        caught = e;
      }
      expect(caught, isA<GatewayCaException>());
      expect(caught.toString(), 'boom');
    });
  });

  group('construction and streams', () {
    test('caCertPath defaults to null and is stored verbatim', () {
      expect(DirectWebSocketTransport().caCertPath, isNull);
      expect(
        DirectWebSocketTransport(caCertPath: '/tmp/ca.pem').caCertPath,
        '/tmp/ca.pem',
      );
      expect(
        DirectWebSocketTransport(caCertPath: '  ').caCertPath,
        '  ',
      );
    });

    test('starts disconnected with silent messages and errors streams', () async {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);
      expect(transport.isConnected, isFalse);

      final messages = <String>[];
      final errors = <Object>[];
      final messageSub = transport.messages.listen(messages.add);
      final errorSub = transport.errors.listen(errors.add);
      addTearDown(messageSub.cancel);
      addTearDown(errorSub.cancel);

      // No channel exists, so nothing can be delivered; one microtask turn
      // flushes anything queued synchronously at listen time.
      await Future<void>.microtask(() {});
      expect(messages, isEmpty);
      expect(errors, isEmpty);
      expect(transport.isConnected, isFalse);
    });

    test('dispose completes every messages and errors listener (broadcast)', () async {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      final messageDoneA = Completer<void>();
      final messageDoneB = Completer<void>();
      final errorDone = Completer<void>();
      final subA = transport.messages.listen(
        (_) {},
        onDone: messageDoneA.complete,
      );
      final subB = transport.messages.listen(
        (_) {},
        onDone: messageDoneB.complete,
      );
      final subErr = transport.errors.listen(
        (_) {},
        onDone: errorDone.complete,
      );
      addTearDown(subA.cancel);
      addTearDown(subB.cancel);
      addTearDown(subErr.cancel);

      transport.dispose();
      await messageDoneA.future;
      await messageDoneB.future;
      await errorDone.future;
      expect(transport.isConnected, isFalse);
    });
  });

  group('send guards (157-160)', () {
    test('send before any connect throws StateError with the exact message', () {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      expect(transport.isConnected, isFalse);
      expect(() => transport.send('{}'), throwsA(_sendStateError()));
    });

    test('send is rejected through the DaemonTransport interface', () {
      final DaemonTransport transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      expect(transport.isConnected, isFalse);
      expect(() => transport.send('{"type":"auth"}'), throwsA(_sendStateError()));
    });

    test('send after close still throws StateError', () async {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      await transport.close();
      expect(transport.isConnected, isFalse);
      expect(() => transport.send('after close'), throwsA(_sendStateError()));
    });

    test('send after dispose still throws StateError', () {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      transport.dispose();
      expect(transport.isConnected, isFalse);
      expect(() => transport.send('after dispose'), throwsA(_sendStateError()));
    });
  });

  group('close and dispose idempotence (166-189)', () {
    test('close before connect is repeatable and keeps send rejected', () async {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      await transport.close();
      expect(transport.isConnected, isFalse);
      await transport.close();
      await transport.close();
      expect(transport.isConnected, isFalse);
      expect(() => transport.send('x'), throwsA(_sendStateError()));
    });

    test('dispose is repeatable and keeps the transport disconnected', () {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      transport.dispose();
      transport.dispose();
      expect(transport.isConnected, isFalse);
      expect(() => transport.send('x'), throwsA(_sendStateError()));
    });
  });

  group('wss fail-closed before any socket (73-81)', () {
    for (final caPath in <String?>[null, '', '  ', '\t\n ']) {
      test('wss without a usable CA path throws GatewayCaException '
          '(${caPath == null ? 'unset' : 'blank of length ${caPath.length}'}), '
          'stays disconnected', () async {
        final transport = DirectWebSocketTransport(caCertPath: caPath);
        addTearDown(transport.dispose);

        await expectLater(
          transport.connect(_wssEndpoint),
          throwsA(_gatewayCa(_wssNoCaMessage)),
        );
        expect(transport.isConnected, isFalse);
        expect(() => transport.send('{}'), throwsA(_sendStateError()));
      });
    }

    test('thrown wss error stringifies to its exact message', () async {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      GatewayCaException? caught;
      try {
        await transport.connect(_wssEndpoint);
      } on GatewayCaException catch (e) {
        caught = e;
      }
      expect(caught, isA<GatewayCaException>());
      expect(caught.toString(), _wssNoCaMessage);
      expect(transport.isConnected, isFalse);
    });

    test('wss with a missing CA file surfaces the not-found message', () async {
      final missing = '${_tempDir().path}/does-not-exist.pem';
      final transport = DirectWebSocketTransport(caCertPath: missing);
      addTearDown(transport.dispose);

      await expectLater(
        transport.connect(_wssEndpoint),
        throwsA(
          _gatewayCa(
            'CA certificate not found at $missing. Copy it from the daemon '
            'host (GetGatewayConfig.caCertPath) and retry.',
          ),
        ),
      );
      expect(transport.isConnected, isFalse);
    });

    test('a failed wss connect does not poison a later close', () async {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      await expectLater(
        transport.connect(_wssEndpoint),
        throwsA(_gatewayCa(_wssNoCaMessage)),
      );
      await transport.close();
      expect(transport.isConnected, isFalse);
      expect(() => transport.send('{}'), throwsA(_sendStateError()));
    });
  });

  group('connect generation guard (66-68)', () {
    test('close superseding a pending connect makes it return silently', () async {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      // connect() suspends at `await _detach()`; close() bumps the
      // generation synchronously, so the pending connect must hit the
      // line-68 guard and complete without touching the network (a ws://
      // endpoint is used: if the guard were missing it would attempt a
      // real handshake instead of returning here).
      final connecting = transport.connect(_wsEndpoint);
      final closed = transport.close();

      await connecting;
      await closed;
      expect(transport.isConnected, isFalse);
      expect(() => transport.send('x'), throwsA(_sendStateError()));
    });

    test('a second connect supersedes the first; the freshest still runs', () async {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      final first = transport.connect(_wsEndpoint);
      // Attach the error expectation before any microtask runs, so the
      // newest connect's failure is handled rather than reported unhandled.
      final second = expectLater(
        transport.connect(_wssEndpoint),
        throwsA(_gatewayCa(_wssNoCaMessage)),
      );

      // The stale first connect returns at the guard...
      await first;
      // ...while the newest connect proceeds to the wss CA check and
      // fails closed, proving the guard did not swallow the live call.
      await second;
      expect(transport.isConnected, isFalse);
    });

    test('connect after close still reaches the wss CA check', () async {
      final transport = DirectWebSocketTransport();
      addTearDown(transport.dispose);

      await transport.close();
      await expectLater(
        transport.connect(_wssEndpoint),
        throwsA(_gatewayCa(_wssNoCaMessage)),
      );
      expect(transport.isConnected, isFalse);
    });
  });

  group('gatewaySecurityContext (195-213)', () {
    test('returns null for null and whitespace-only paths', () {
      expect(gatewaySecurityContext(null), isNull);
      expect(gatewaySecurityContext(''), isNull);
      expect(gatewaySecurityContext('  '), isNull);
      expect(gatewaySecurityContext(' \t\n '), isNull);
    });

    test('missing file throws with the exact not-found message incl. path', () {
      final missing = '${_tempDir().path}/absent.pem';

      expect(
        () => gatewaySecurityContext(missing),
        throwsA(
          _gatewayCa(
            'CA certificate not found at $missing. Copy it from the daemon '
            'host (GetGatewayConfig.caCertPath) and retry.',
          ),
        ),
      );
    });

    test('invalid CA bytes throw a could-not-be-read GatewayCaException', () {
      final invalidCa = File('${_tempDir().path}/ca.pem')
        ..writeAsBytesSync(<int>[0, 1, 2, 3, 255]);

      expect(
        () => gatewaySecurityContext(invalidCa.path),
        throwsA(
          isA<GatewayCaException>().having(
            (e) => e.message,
            'message',
            startsWith(
              'CA certificate at ${invalidCa.path} could not be read: ',
            ),
          ),
        ),
      );
    });

    test('the thrown missing-file error stringifies to its message', () {
      final missing = '${_tempDir().path}/absent.pem';

      GatewayCaException? caught;
      try {
        gatewaySecurityContext(missing);
      } on GatewayCaException catch (e) {
        caught = e;
      }
      expect(
        caught.toString(),
        'CA certificate not found at $missing. Copy it from the daemon '
        'host (GetGatewayConfig.caCertPath) and retry.',
      );
    });
  });
}
