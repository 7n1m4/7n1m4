// SPDX-License-Identifier: MIT

// Deterministic edge-case coverage for daemon_client/live_session_client.dart:
// connect/send/close lifecycle, unavailable frames (gated verb / timeout),
// pre-subscription early-frame ordering, blank/send-before-connect guards,
// and idempotent close. No socket, no daemon, no wall-clock waits.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/live_session_client.dart';
import 'package:flutter_test/flutter_test.dart';

/// Deterministic DaemonClient double for live-session edge cases.
class _FakeDaemonClient extends DaemonClient {
  _FakeDaemonClient({
    this.failConnect = false,
    this.failSend = false,
    this.transportErrorOnCall = false,
  }) : super(transportFactory: () => throw StateError('no transport'));

  final List<Map<String, dynamic>> subscribeRequests = <Map<String, dynamic>>[];
  final List<Map<String, dynamic>> unsubscribeRequests = <Map<String, dynamic>>[];
  final List<Map<String, dynamic>> sendRequests = <Map<String, dynamic>>[];
  final List<Map<String, dynamic>> closeRequests = <Map<String, dynamic>>[];

  final List<void Function(GatewayEventFrame event)> _listeners =
      <void Function(GatewayEventFrame event)>[];

  final bool failConnect;
  final bool failSend;
  final bool transportErrorOnCall;

  /// When set, `live_session.connect` returns a future the test completes
  /// manually, so frames can be emitted while connect is in flight.
  Completer<RpcReply>? _connectCompleter;

  RpcReply? replyFor(String action) => _replies[action];
  final Map<String, RpcReply> _replies = <String, RpcReply>{};

  void setReply(String action, RpcReply reply) => _replies[action] = reply;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (transportErrorOnCall) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: 'socket closed',
      );
    }
    switch (action) {
      case 'event.subscribe':
        subscribeRequests.add(payload!);
        return RpcReply(action: action, ok: true, id: payload['id']);
      case 'live_session.connect':
        if (_connectCompleter != null) {
          final completer = _connectCompleter!;
          _connectCompleter = null;
          return completer.future;
        }
        if (failConnect) {
          return RpcReply(
            action: action,
            ok: false,
            error: const RpcError(
              code: 'rpc_actions_disabled',
              message: 'Actions are disabled.',
            ),
            id: payload?['id'],
          );
        }
        return const RpcReply(action: 'live_session.connect', ok: true);
      case 'live_session.send':
        sendRequests.add(payload!);
        if (failSend) {
          return RpcReply(
            action: action,
            ok: false,
            error: const RpcError(
              code: 'rpc_actions_disabled',
              message: 'Actions are disabled.',
            ),
          );
        }
        return const RpcReply(action: 'live_session.send', ok: true);
      case 'live_session.close':
        closeRequests.add(payload!);
        return const RpcReply(action: 'live_session.close', ok: true);
      case 'event.unsubscribe':
        unsubscribeRequests.add(payload!);
        return const RpcReply(action: 'event.unsubscribe', ok: true);
      default:
        return RpcReply(
          action: action,
          ok: false,
          error: const RpcError(code: 'rpc_unknown_method', message: 'unknown'),
        );
    }
  }

  /// Begin a deferred connect so the test can emit frames while in flight.
  void deferConnect() {
    _connectCompleter = Completer<RpcReply>();
  }

  /// Resolve the deferred `live_session.connect`.
  void completeConnect({bool ok = true, RpcError? error}) {
    final completer = _connectCompleter;
    if (completer == null || completer.isCompleted) return;
    completer.complete(RpcReply(
      action: 'live_session.connect',
      ok: ok,
      error: error,
    ));
    // Do not clear _connectCompleter here: connect() has not yet resumed
    // past event.subscribe to await it. It is cleared inside connect() once
    // consumed, so a subsequent call always gets a fresh reply.
  }

  @override
  void Function() onEvent(void Function(GatewayEventFrame event) listener) {
    _listeners.add(listener);
    return () {
      _listeners.remove(listener);
    };
  }

  void emitLiveFrame({
    required String sessionId,
    required Object message,
    int seq = 0,
    int tsMs = 0,
  }) {
    final event = GatewayEventFrame(
      topic: EventTopic.liveSessionFrame,
      rawTopic: 'live_session.frame',
      data: <String, dynamic>{
        'sessionId': sessionId,
        'message': message,
        'seq': seq,
        'ts_ms': tsMs,
      },
    );
    for (final listener in List<void Function(GatewayEventFrame)>.of(_listeners)) {
      listener(event);
    }
  }

  void emitWrongSessionFrame() {
    emitLiveFrame(
      sessionId: 'other-session',
      message: '{"type":"rejection"}',
    );
  }
}

/// Pump the microtask queue so async broadcast-stream deliveries land.
Future<void> _pump() => Future<void>.microtask(() {});

void main() {
  group('connect/send/close lifecycle', () {
    test('happy path: connect then send then close', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      expect(subject.state, LiveSessionState.idle);
      expect(subject.sessionId, isNull);

      final state = await subject.connect(
        setup: buildLiveSetupMessage(voiceName: 'Puck'),
      );
      expect(state, LiveSessionState.connected);
      expect(subject.sessionId, isNotNull);
      expect(client.subscribeRequests.length, 1);
      expect(client.subscribeRequests.first['topics'],
          <String>['live_session.frame']);

      final sent = await subject.send(
        jsonEncode(<String, dynamic>{'clientContent': <String, dynamic>{'turns': <dynamic>[]}}),
      );
      expect(sent, isTrue);
      expect(client.sendRequests.length, 1);
      expect(client.sendRequests.first['sessionId'], subject.sessionId);

      await subject.close();
      expect(subject.state, LiveSessionState.closed);
      expect(subject.sessionId, isNull);
      expect(client.closeRequests.length, 1);
      expect(client.unsubscribeRequests.length, 1);

      await subject.dispose();
    });

    test('connect while already active returns current state without reconnecting', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      await subject.connect();
      expect(subject.state, LiveSessionState.connected);
      final subscribeCount = client.subscribeRequests.length;

      final state = await subject.connect();
      expect(state, LiveSessionState.connected);
      expect(client.subscribeRequests.length, subscribeCount);

      await subject.close();
      await subject.dispose();
    });

    test('close is idempotent and unsubscribe fires once', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      await subject.connect();
      await subject.close();
      await subject.close();
      await subject.close();

      expect(subject.state, LiveSessionState.closed);
      expect(client.unsubscribeRequests.length, 1);
      expect(client.closeRequests.length, 1);

      await subject.dispose();
    });

    test('send before connect returns false and does not issue live_session.send', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      expect(await subject.send('{"type":"rejection"}'), isFalse);
      expect(client.sendRequests, isEmpty);

      await subject.dispose();
    });

    test('send with blank message returns false and does not issue live_session.send', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      await subject.connect();
      expect(await subject.send('   '), isFalse);
      expect(client.sendRequests, isEmpty);

      await subject.close();
      await subject.dispose();
    });
  });

  group('unavailable / error frames', () {
    test('gated verb rpc_actions_disabled lands in unavailable with reason', () async {
      final client = _FakeDaemonClient(failConnect: true);
      final subject = LiveSessionRelayClient(client: client);

      final state = await subject.connect();
      expect(state, LiveSessionState.unavailable);
      expect(subject.unavailableReason, isNotEmpty);
      expect(subject.unavailableReason, contains('Actions are disabled'));
      expect(subject.sessionId, isNull);

      await subject.dispose();
    });

    test('live_session.send failure transitions to unavailable and returns false', () async {
      final client = _FakeDaemonClient(failSend: true);
      final subject = LiveSessionRelayClient(client: client);

      await subject.connect();
      expect(subject.state, LiveSessionState.connected);

      expect(await subject.send('{"type":"rejection"}'), isFalse);
      expect(subject.state, LiveSessionState.unavailable);
      expect(subject.unavailableReason, isNotEmpty);

      await subject.dispose();
    });

    test('transport error on call lands in unavailable and clears session id', () async {
      final client = _FakeDaemonClient(transportErrorOnCall: true);
      final subject = LiveSessionRelayClient(client: client);

      final state = await subject.connect();
      expect(state, LiveSessionState.unavailable);
      expect(subject.sessionId, isNull);
      expect(subject.unavailableReason, isNotEmpty);

      await subject.dispose();
    });
  });

  group('pre-subscription ordering', () {
    test('frames arriving while connect is in flight are buffered and flushed on connect', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      client.deferConnect();

      const sessionId = 'live-test-1';
      final received = <LiveSessionFrame>[];
      final sub = subject.frames.listen(received.add);

      final connectFuture = subject.connect(sessionId: sessionId);
      // Emit while connect is in flight: listener registered, reply pending.
      client.emitLiveFrame(
        sessionId: sessionId,
        message: '{"type":"early"}',
        seq: 1,
        tsMs: 100,
      );
      expect(received, isEmpty); // buffered while connecting

      client.completeConnect(ok: true);
      await connectFuture;
      await _pump(); // async broadcast delivery
      expect(subject.state, LiveSessionState.connected);
      expect(received.length, 1);
      expect(received.first.sessionId, sessionId);
      expect(received.first.message, '{"type":"early"}');
      expect(received.first.seq, 1);

      await sub.cancel();
      await subject.close();
      await subject.dispose();
    });

    test('frames arriving before connect fail are rolled back, not delivered', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      client.deferConnect();

      const sessionId = 'live-test-2';
      final received = <LiveSessionFrame>[];
      final sub = subject.frames.listen(received.add);

      final connectFuture = subject.connect(sessionId: sessionId);
      client.emitLiveFrame(
        sessionId: sessionId,
        message: '{"type":"early"}',
        seq: 1,
      );
      client.completeConnect(ok: false,
          error: const RpcError(code: 'rpc_actions_disabled', message: 'no'));
      await connectFuture;
      await _pump();

      expect(subject.state, LiveSessionState.unavailable);
      expect(received, isEmpty); // rolled back

      await sub.cancel();
      await subject.dispose();
    });

    test('frames for a different session id are ignored', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      final received = <LiveSessionFrame>[];
      final sub = subject.frames.listen(received.add);

      await subject.connect(sessionId: 'live-test-3');
      client.emitWrongSessionFrame();
      client.emitLiveFrame(
        sessionId: 'live-test-3',
        message: '{"type":"real"}',
        seq: 9,
      );
      await _pump();

      expect(received.length, 1);
      expect(received.first.message, '{"type":"real"}');
      expect(received.first.seq, 9);

      await sub.cancel();
      await subject.close();
      await subject.dispose();
    });

    test('non-string message fields are ignored', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      final received = <LiveSessionFrame>[];
      final sub = subject.frames.listen(received.add);

      await subject.connect(sessionId: 'live-test-4');
      client.emitLiveFrame(sessionId: 'live-test-4', message: 123, seq: 2);
      await _pump();

      expect(received, isEmpty);

      await sub.cancel();
      await subject.close();
      await subject.dispose();
    });
  });

  group('pcm chunk decoding', () {
    test('inlineData audio/pcm chunks are decoded and emitted on pcmChunks', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      final pcm = Uint8List.fromList(<int>[0x01, 0x02, 0x03, 0x04]);
      final b64 = base64Encode(pcm);
      final message = jsonEncode(<String, dynamic>{
        'serverContent': <String, dynamic>{
          'modelTurn': <String, dynamic>{
            'parts': <dynamic>[
              <String, dynamic>{
                'inlineData': <String, dynamic>{
                  'mimeType': 'audio/pcm;rate=24000',
                  'data': b64,
                },
              },
            ],
          },
        },
      });

      final received = <LivePcmChunk>[];
      final sub = subject.pcmChunks.listen(received.add);

      await subject.connect(sessionId: 'live-pcm');
      client.emitLiveFrame(sessionId: 'live-pcm', message: message);
      await _pump();

      expect(received.length, 1);
      expect(received.first.bytes, pcm);
      expect(received.first.sampleRate, 24000);

      await sub.cancel();
      await subject.close();
      await subject.dispose();
    });

    test('malformed frames and non-pcm parts are skipped, never thrown', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      final received = <LivePcmChunk>[];
      final sub = subject.pcmChunks.listen(received.add);

      await subject.connect(sessionId: 'live-pcm-bad');
      client.emitLiveFrame(sessionId: 'live-pcm-bad', message: 'not json');
      client.emitLiveFrame(
        sessionId: 'live-pcm-bad',
        message: jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{
            'modelTurn': <String, dynamic>{
              'parts': <dynamic>[
                <String, dynamic>{
                  'inlineData': <String, dynamic>{
                    'mimeType': 'audio/pcm',
                    'data': '!!!not-base64!!!',
                  },
                },
              ],
            },
          },
        }),
      );
      await _pump();

      expect(received, isEmpty);

      await sub.cancel();
      await subject.close();
      await subject.dispose();
    });
  });

  group('dispose', () {
    test('dispose closes all broadcast streams and is safe to repeat', () async {
      final client = _FakeDaemonClient();
      final subject = LiveSessionRelayClient(client: client);

      await subject.connect();
      await subject.dispose();
      await subject.dispose(); // no throw on repeat

      expect(subject.state, LiveSessionState.closed);

      final states = <LiveSessionState>[];
      final sub = subject.stateStream.listen(states.add);
      expect(states, isEmpty); // stream closed, nothing can be delivered

      await sub.cancel();
    });
  });
}
