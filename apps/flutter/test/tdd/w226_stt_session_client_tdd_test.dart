// SPDX-License-Identifier: MIT
//
// W226 TDD sweep for stt_session_client.dart uncovered branches:
// second-connect-while-active (158), !ok connect/send exact reasons
// (210-212, 274-275), generic-throw '$e' reasons (238-239, 284-285),
// DaemonClientException send (281), empty audio (263), generation
// guards in connect/send/close, null-session-id frames (375), and
// malformed-frame containment (425). Reuses FakeChatClient patterns
// from support/fakes.dart / stt_session_client_test.dart.

import 'dart:async';
import 'dart:collection';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fakes.dart';

Future<void> _pump() async {
  for (var i = 0; i < 10; i++) {
    await Future<void>.microtask(() {});
  }
}

RpcReply _ok(String action, [Map<String, dynamic> data = const {}]) =>
    RpcReply(action: action, ok: true, data: data);

RpcReply _fail(String action, String? message) => RpcReply(
      action: action,
      ok: false,
      error: message == null
          ? null
          : RpcError(code: 'rpc_error', message: message),
    );

const _connectData = <String, dynamic>{
  'sessionId': 'stt-minted-1',
  'connected': true,
  'providerId': 'deepgram-transcription',
  'model': 'nova-3',
};

/// Async-handler fake: gates individual RPCs on Completers.
class _AsyncFakeChatClient extends FakeChatClient {
  Future<RpcReply> Function(String action, Map<String, dynamic>? payload)?
      asyncHandler;

  final List<(String, Map<String, dynamic>?)> calls =
      <(String, Map<String, dynamic>?)>[];

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action, payload));
    final handler = asyncHandler;
    if (handler != null) return handler(action, payload);
    return super.call(action, payload: payload);
  }

  List<String> get actions => calls.map((c) => c.$1).toList();
}

Future<RpcReply> _standard(
  String action,
  Map<String, dynamic>? payload,
) async {
  if (action == 'event.subscribe') {
    return _ok(action, <String, dynamic>{'topics': <String>[]});
  }
  if (action == 'stt_session.connect') return _ok(action, _connectData);
  return _ok(action);
}

(_AsyncFakeChatClient, SttSessionClient) _make(
  Future<RpcReply> Function(String, Map<String, dynamic>?) handler,
) {
  final fake = _AsyncFakeChatClient()..asyncHandler = handler;
  final client = SttSessionClient(client: fake);
  addTearDown(() async {
    await client.dispose();
    fake.dispose();
  });
  return (fake, client);
}

void _injectFrame(
  FakeChatClient fake, {
  required String sessionId,
  required String kind,
  required String text,
}) {
  fake.emitEvent(
    GatewayEventFrame(
      topic: EventTopic.sttSessionFrame,
      rawTopic: EventTopic.sttSessionFrame.wireName,
      data: <String, dynamic>{
        'sessionId': sessionId,
        'kind': kind,
        'text': text,
        'seq': 7,
        'ts_ms': 1700000000200,
      },
    ),
  );
}

class _ThrowingMap extends MapBase<String, dynamic> {
  @override
  dynamic operator [](Object? key) => throw StateError('map boom');

  @override
  void operator []=(String key, dynamic value) {}

  @override
  void clear() {}

  @override
  bool containsKey(Object? key) => true;

  @override
  void remove(Object? key) {}

  @override
  Iterable<String> get keys => const <String>[];
}

void main() {
  group('second connect while active (158)', () {
    test('while connected returns connected, issues no RPC, keeps id',
        () async {
      final (fake, client) = _make(_standard);
      expect(await client.connect(), SttSessionState.connected);
      expect(fake.actions, <String>['event.subscribe', 'stt_session.connect']);
      fake.calls.clear();

      expect(
        await client.connect(providerId: 'other-provider'),
        SttSessionState.connected,
      );
      expect(fake.calls, isEmpty);
      expect(client.state, SttSessionState.connected);
      expect(client.sessionId, 'stt-minted-1');
      expect(client.providerId, 'deepgram-transcription');
    });

    test('while connecting returns connecting, single subscribe issued',
        () async {
      final subscribeGate = Completer<RpcReply>();
      final (fake, client) = _make((action, payload) async {
        if (action == 'event.subscribe') return subscribeGate.future;
        return _standard(action, payload);
      });

      final first = client.connect();
      await _pump();
      expect(client.state, SttSessionState.connecting);

      expect(await client.connect(), SttSessionState.connecting);
      expect(fake.actions, <String>['event.subscribe']);

      subscribeGate.complete(_ok('event.subscribe'));
      expect(await first, SttSessionState.connected);
      expect(fake.actions, <String>['event.subscribe', 'stt_session.connect']);
      expect(client.sessionId, 'stt-minted-1');
    });
  });

  group('connect !ok exact reasons (210-212)', () {
    test('connect error message becomes unavailableReason verbatim',
        () async {
      final (fake, client) = _make((action, payload) async {
        if (action == 'stt_session.connect') {
          return _fail(action, 'deepgram disabled exact');
        }
        return _standard(action, payload);
      });
      final states = <SttSessionState>[];
      final sub = client.stateStream.listen(states.add);
      addTearDown(sub.cancel);

      expect(await client.connect(), SttSessionState.unavailable);
      expect(client.state, SttSessionState.unavailable);
      expect(client.unavailableReason, 'deepgram disabled exact');
      expect(client.sessionId, isNull);
      await _pump();
      expect(states, <SttSessionState>[
        SttSessionState.connecting,
        SttSessionState.unavailable,
      ]);
      expect(fake.actions, <String>['event.subscribe', 'stt_session.connect']);
    });

    test('connect !ok without error uses fallback reason', () async {
      final (_, client) = _make((action, payload) async {
        if (action == 'stt_session.connect') return _fail(action, null);
        return _standard(action, payload);
      });

      expect(await client.connect(), SttSessionState.unavailable);
      expect(client.unavailableReason, 'stt_session.connect failed.');
      expect(client.sessionId, isNull);
    });

    test('subscribe !ok exact reason, connect never issued', () async {
      final (fake, client) = _make((action, payload) async {
        if (action == 'event.subscribe') {
          return _fail(action, 'subscribe denied exact');
        }
        return _standard(action, payload);
      });

      expect(await client.connect(), SttSessionState.unavailable);
      expect(client.unavailableReason, 'subscribe denied exact');
      expect(fake.actions, <String>['event.subscribe']);
    });

    test('subscribe !ok without error uses fallback reason', () async {
      final (fake, client) = _make((action, payload) async {
        if (action == 'event.subscribe') return _fail(action, null);
        return _standard(action, payload);
      });

      expect(await client.connect(), SttSessionState.unavailable);
      expect(client.unavailableReason, 'event.subscribe failed.');
      expect(fake.actions, <String>['event.subscribe']);
    });
  });

  group('connect throwing (235-239)', () {
    test('DaemonClientException message becomes unavailableReason', () async {
      final (_, client) = _make((action, payload) async {
        if (action == 'stt_session.connect') {
          throw const DaemonClientException(
            kind: DaemonFailureKind.rpc,
            message: 'connect rpc exact',
          );
        }
        return _standard(action, payload);
      });

      expect(await client.connect(), SttSessionState.unavailable);
      expect(client.unavailableReason, 'connect rpc exact');
      expect(client.sessionId, isNull);
    });

    test('generic Object throw becomes unavailable with \$e verbatim',
        () async {
      final (_, client) = _make((action, payload) async {
        if (action == 'stt_session.connect') throw 'connect-plain-boom';
        return _standard(action, payload);
      });

      expect(await client.connect(), SttSessionState.unavailable);
      expect(client.unavailableReason, 'connect-plain-boom');
      expect(client.sessionId, isNull);
    });

    test('generic throw at subscribe stage also lands unavailable \$e',
        () async {
      final (fake, client) = _make((action, payload) async {
        if (action == 'event.subscribe') throw 'subscribe-plain-boom';
        return _standard(action, payload);
      });

      expect(await client.connect(), SttSessionState.unavailable);
      expect(client.unavailableReason, 'subscribe-plain-boom');
      expect(fake.actions, <String>['event.subscribe']);
    });
  });

  group('empty audio (263)', () {
    test('empty/whitespace audio returns false, no RPC, stays connected',
        () async {
      final (fake, client) = _make(_standard);
      expect(await client.connect(), SttSessionState.connected);
      fake.calls.clear();

      expect(await client.sendAudio(''), isFalse);
      expect(await client.sendAudio('   '), isFalse);
      expect(await client.sendAudio('\t\n'), isFalse);
      expect(await client.sendChunk(Uint8List(0)), isFalse);

      expect(fake.calls, isEmpty);
      expect(client.state, SttSessionState.connected);
      expect(client.sessionId, 'stt-minted-1');
      expect(client.unavailableReason, isNull);
    });
  });

  group('send failures (274-275, 281, 284-285)', () {
    test('!ok send reply: false, unavailable exact reason, id cleared',
        () async {
      final (fake, client) = _make((action, payload) async {
        if (action == 'stt_session.send') {
          return _fail(action, 'send rejected exact');
        }
        return _standard(action, payload);
      });
      await client.connect();
      fake.calls.clear();

      expect(await client.sendAudio('QUJD'), isFalse);
      expect(fake.calls.single.$1, 'stt_session.send');
      expect(fake.calls.single.$2, <String, dynamic>{
        'sessionId': 'stt-minted-1',
        'audio': 'QUJD',
      });
      expect(client.state, SttSessionState.unavailable);
      expect(client.unavailableReason, 'send rejected exact');
      expect(client.sessionId, isNull);
    });

    test('!ok send without error uses fallback reason', () async {
      final (_, client) = _make((action, payload) async {
        if (action == 'stt_session.send') return _fail(action, null);
        return _standard(action, payload);
      });
      await client.connect();

      expect(await client.sendAudio('QUJD'), isFalse);
      expect(client.state, SttSessionState.unavailable);
      expect(client.unavailableReason, 'stt_session.send failed.');
      expect(client.sessionId, isNull);
    });

    test('DaemonClientException send: false, unavailable e.message',
        () async {
      final (_, client) = _make((action, payload) async {
        if (action == 'stt_session.send') {
          throw const DaemonClientException(
            kind: DaemonFailureKind.transport,
            message: 'send socket exact',
          );
        }
        return _standard(action, payload);
      });
      await client.connect();

      expect(await client.sendAudio('QUJD'), isFalse);
      expect(client.state, SttSessionState.unavailable);
      expect(client.unavailableReason, 'send socket exact');
      expect(client.sessionId, isNull);
    });

    test('generic throw send: false, unavailable \$e verbatim', () async {
      final (_, client) = _make((action, payload) async {
        if (action == 'stt_session.send') throw 'send-plain-boom';
        return _standard(action, payload);
      });
      await client.connect();

      expect(await client.sendAudio('QUJD'), isFalse);
      expect(client.state, SttSessionState.unavailable);
      expect(client.unavailableReason, 'send-plain-boom');
      expect(client.sessionId, isNull);
    });
  });

  group('connect generation guards', () {
    test('close during subscribe: late subscribe does not connect (177)',
        () async {
      final subscribeGate = Completer<RpcReply>();
      final (fake, client) = _make((action, payload) async {
        if (action == 'event.subscribe') return subscribeGate.future;
        return _standard(action, payload);
      });

      final connecting = client.connect();
      await _pump();
      await client.close();
      expect(client.state, SttSessionState.closed);

      subscribeGate.complete(_ok('event.subscribe'));
      expect(await connecting, SttSessionState.closed);
      expect(fake.actions, <String>['event.subscribe']);
      expect(client.sessionId, isNull);
      expect(client.unavailableReason, isNull);
    });

    test('close during connect: late DaemonClientException stays closed (235)',
        () async {
      final connectGate = Completer<RpcReply>();
      final (fake, client) = _make((action, payload) async {
        if (action == 'stt_session.connect') return connectGate.future;
        return _standard(action, payload);
      });

      final connecting = client.connect();
      await _pump();
      await client.close();
      expect(client.state, SttSessionState.closed);

      connectGate.completeError(
        const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'late connect rpc boom',
        ),
      );
      expect(await connecting, SttSessionState.closed);
      expect(client.state, SttSessionState.closed);
      expect(client.unavailableReason, isNull);
      expect(client.sessionId, isNull);
      expect(fake.actions.contains('stt_session.close'), isFalse);
    });

    test('close during connect: late generic throw stays closed (238)',
        () async {
      final connectGate = Completer<RpcReply>();
      final (fake, client) = _make((action, payload) async {
        if (action == 'stt_session.connect') return connectGate.future;
        return _standard(action, payload);
      });

      final connecting = client.connect();
      await _pump();
      await client.close();

      connectGate.completeError('late-connect-plain-boom');
      expect(await connecting, SttSessionState.closed);
      expect(client.state, SttSessionState.closed);
      expect(client.unavailableReason, isNull);
      expect(client.sessionId, isNull);
      expect(fake.actions.contains('stt_session.close'), isFalse);
    });

    test('superseded connect reply without sessionId releases nothing (202)',
        () async {
      final connectGate = Completer<RpcReply>();
      final (fake, client) = _make((action, payload) async {
        if (action == 'stt_session.connect') return connectGate.future;
        return _standard(action, payload);
      });

      final connecting = client.connect();
      await _pump();
      await client.close();

      connectGate.complete(_ok('stt_session.connect', <String, dynamic>{}));
      expect(await connecting, SttSessionState.closed);
      expect(client.state, SttSessionState.closed);
      expect(client.sessionId, isNull);
      expect(fake.actions.contains('stt_session.close'), isFalse);
    });

    test('superseded connect reply with minted id releases exactly that id',
        () async {
      final connectGate = Completer<RpcReply>();
      final (fake, client) = _make((action, payload) async {
        if (action == 'stt_session.connect') return connectGate.future;
        return _standard(action, payload);
      });

      final connecting = client.connect();
      await _pump();
      await client.close();

      connectGate.complete(
        _ok('stt_session.connect', <String, dynamic>{
          'sessionId': 'late-minted-w226',
        }),
      );
      expect(await connecting, SttSessionState.closed);
      expect(client.state, SttSessionState.closed);
      expect(client.sessionId, isNull);
      final closes = fake.calls
          .where((c) => c.$1 == 'stt_session.close')
          .map((c) => c.$2?['sessionId'])
          .toList();
      expect(closes, <String?>['late-minted-w226']);
    });
  });

  group('send generation guards', () {
    test('late !ok send after close: false, stays closed, no reason (273)',
        () async {
      final sendGate = Completer<RpcReply>();
      final (fake, client) = _make((action, payload) async {
        if (action == 'stt_session.send') return sendGate.future;
        return _standard(action, payload);
      });
      await client.connect();

      final sending = client.sendAudio('QUJD');
      await _pump();
      await client.close();
      expect(client.state, SttSessionState.closed);

      sendGate.complete(_fail('stt_session.send', 'late send rejected'));
      expect(await sending, isFalse);
      expect(client.state, SttSessionState.closed);
      expect(client.unavailableReason, isNull);
      expect(client.sessionId, isNull);
      expect(fake.actions, <String>[
        'event.subscribe',
        'stt_session.connect',
        'stt_session.send',
        'stt_session.close',
        'event.unsubscribe',
      ]);
    });

    test('late generic send throw after close: false, stays closed (284)',
        () async {
      final sendGate = Completer<RpcReply>();
      final (_, client) = _make((action, payload) async {
        if (action == 'stt_session.send') return sendGate.future;
        return _standard(action, payload);
      });
      await client.connect();

      final sending = client.sendAudio('QUJD');
      await _pump();
      await client.close();

      sendGate.completeError('late-send-plain-boom');
      expect(await sending, isFalse);
      expect(client.state, SttSessionState.closed);
      expect(client.unavailableReason, isNull);
      expect(client.sessionId, isNull);
    });

    test('late DaemonClientException send after close: false, closed (280)',
        () async {
      final sendGate = Completer<RpcReply>();
      final (_, client) = _make((action, payload) async {
        if (action == 'stt_session.send') return sendGate.future;
        return _standard(action, payload);
      });
      await client.connect();

      final sending = client.sendAudio('QUJD');
      await _pump();
      await client.close();

      sendGate.completeError(
        const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'late send rpc boom',
        ),
      );
      expect(await sending, isFalse);
      expect(client.state, SttSessionState.closed);
      expect(client.unavailableReason, isNull);
    });
  });

  group('close generation guards', () {
    test('superseded close during release does no unsubscribe/cleanup (308)',
        () async {
      final releaseGates = <Completer<RpcReply>>[];
      final (fake, client) = _make((action, payload) async {
        if (action == 'stt_session.close') {
          final gate = Completer<RpcReply>();
          releaseGates.add(gate);
          return gate.future;
        }
        return _standard(action, payload);
      });
      await client.connect();
      fake.calls.clear();

      final close1 = client.close();
      await _pump();
      expect(releaseGates, hasLength(1));
      expect(client.state, SttSessionState.connected);

      final close2 = client.close();
      await _pump();
      expect(releaseGates, hasLength(2));

      releaseGates[0].complete(_ok('stt_session.close'));
      await close1;
      // Superseded close1 must not unsubscribe, detach, or transition.
      expect(client.state, SttSessionState.connected);
      expect(client.sessionId, 'stt-minted-1');
      expect(
        fake.calls.where((c) => c.$1 == 'event.unsubscribe'),
        isEmpty,
      );

      releaseGates[1].complete(_ok('stt_session.close'));
      await close2;
      expect(client.state, SttSessionState.closed);
      expect(client.sessionId, isNull);
      expect(fake.actions, <String>[
        'stt_session.close',
        'stt_session.close',
        'event.unsubscribe',
      ]);
      expect(
        fake.calls
            .where((c) => c.$1 == 'stt_session.close')
            .map((c) => c.$2?['sessionId'])
            .toList(),
        <String?>['stt-minted-1', 'stt-minted-1'],
      );
    });

    test('superseded close during unsubscribe does no cleanup (319)',
        () async {
      final unsubscribeGates = <Completer<RpcReply>>[];
      final (fake, client) = _make((action, payload) async {
        if (action == 'event.unsubscribe') {
          final gate = Completer<RpcReply>();
          unsubscribeGates.add(gate);
          return gate.future;
        }
        return _standard(action, payload);
      });
      await client.connect();
      fake.calls.clear();

      final close1 = client.close();
      await _pump();
      expect(unsubscribeGates, hasLength(1));

      final close2 = client.close();
      await _pump();
      expect(unsubscribeGates, hasLength(2));

      unsubscribeGates[0].complete(_ok('event.unsubscribe'));
      await close1;
      // Superseded close1 returns before detach/clear/transition.
      expect(client.state, SttSessionState.connected);
      expect(client.sessionId, 'stt-minted-1');

      unsubscribeGates[1].complete(_ok('event.unsubscribe'));
      await close2;
      expect(client.state, SttSessionState.closed);
      expect(client.sessionId, isNull);
      expect(fake.actions, <String>[
        'stt_session.close',
        'event.unsubscribe',
        'stt_session.close',
        'event.unsubscribe',
      ]);
    });
  });

  group('frame guards', () {
    test('frame while sessionId null (connecting) is ignored (375)',
        () async {
      final connectGate = Completer<RpcReply>();
      final (fake, client) = _make((action, payload) async {
        if (action == 'stt_session.connect') return connectGate.future;
        return _standard(action, payload);
      });

      final frames = <SttSessionFrame>[];
      final sub = client.frames.listen(frames.add);
      addTearDown(sub.cancel);

      final connecting = client.connect();
      await _pump();
      expect(client.state, SttSessionState.connecting);
      expect(client.sessionId, isNull);

      _injectFrame(fake,
          sessionId: 'stt-minted-1', kind: 'final', text: 'too-early');
      await _pump();
      expect(frames, isEmpty);

      connectGate.complete(_ok('stt_session.connect', _connectData));
      expect(await connecting, SttSessionState.connected);

      _injectFrame(fake,
          sessionId: 'stt-minted-1', kind: 'final', text: 'on-time');
      await _pump();
      expect(frames.map((f) => f.text), <String>['on-time']);
      expect(frames.single.sessionId, 'stt-minted-1');
      expect(frames.single.isFinal, isTrue);
    });

    test('malformed throwing-map frame is swallowed, client survives (425)',
        () async {
      final (fake, client) = _make(_standard);
      await client.connect();

      final frames = <SttSessionFrame>[];
      final sub = client.frames.listen(frames.add);
      addTearDown(sub.cancel);

      fake.emitEvent(
        GatewayEventFrame(
          topic: EventTopic.sttSessionFrame,
          rawTopic: EventTopic.sttSessionFrame.wireName,
          data: _ThrowingMap(),
        ),
      );
      await _pump();
      expect(frames, isEmpty);
      expect(client.state, SttSessionState.connected);
      expect(client.sessionId, 'stt-minted-1');

      _injectFrame(fake,
          sessionId: 'stt-minted-1', kind: 'interim', text: 'still-alive');
      await _pump();
      expect(frames.map((f) => f.text), <String>['still-alive']);
      expect(frames.single.isInterim, isTrue);
    });
  });
}
