// SPDX-License-Identifier: GPL-3.0-or-later
//
// Streaming-STT session client tests over FakeChatClient (support/fakes).
// Wire shapes mirror crates/anima-channel/src/wire.rs SttSession* (landed
// f8ebc252): daemon-minted sessionId on connect, base64 `audio` chunks on
// send, interim/final/error transcript frames on `stt_session.frame`.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/protocol.dart';
import 'package:anima_control/daemon_client/rpc.dart';
import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/fakes.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

class _Harness {
  _Harness(this.fake, this.client, this.calls);

  final FakeChatClient fake;
  final SttSessionClient client;

  /// (action, payload) for every RPC the client issued, in order.
  final List<(String, Map<String, dynamic>?)> calls;
}

_Harness _harness({bool connectOk = true, bool includeSessionId = true}) {
  final fake = FakeChatClient();
  final calls = <(String, Map<String, dynamic>?)>[];
  fake.onCall = (action, payload) {
    calls.add((action, payload));
    if (action == 'event.subscribe' || action == 'stt_session.connect') {
      return RpcReply(
        action: action,
        ok: connectOk,
        data: action == 'stt_session.connect' && connectOk
            ? <String, dynamic>{
                if (includeSessionId) 'sessionId': 'stt-minted-1',
                'connected': true,
                'providerId': 'deepgram-transcription',
                'model': 'nova-3',
              }
            : <String, dynamic>{'topics': <String>[]},
        error: connectOk
            ? null
            : const RpcError(code: 'x', message: 'stt disabled in test'),
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  };
  return _Harness(fake, SttSessionClient(client: fake), calls);
}

void _injectFrame(
  FakeChatClient fake, {
  required String sessionId,
  required String kind,
  required String text,
  String? error,
  EventTopic topic = EventTopic.sttSessionFrame,
}) {
  fake.emitEvent(
    GatewayEventFrame(
      topic: topic,
      rawTopic: topic.wireName,
      data: <String, dynamic>{
        'sessionId': sessionId,
        'kind': kind,
        'text': text,
        if (error != null) 'error': error,
        'seq': 7,
        'ts_ms': 1700000000200,
      },
    ),
  );
}

/// [FakeChatClient] with an async handler seam, so tests can gate an RPC
/// on a [Completer] (the shared fake's `onCall` is synchronous).
class _AsyncFakeChatClient extends FakeChatClient {
  Future<RpcReply> Function(String action, Map<String, dynamic>? payload)?
      asyncHandler;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    final handler = asyncHandler;
    if (handler != null) return handler(action, payload);
    return super.call(action, payload: payload);
  }
}

bool _containsKeyDeep(Object? value, Set<String> needles) {
  if (value is Map) {
    for (final entry in value.entries) {
      if (entry.key is String && needles.contains(entry.key)) return true;
      if (_containsKeyDeep(entry.value, needles)) return true;
    }
  } else if (value is List) {
    for (final item in value) {
      if (_containsKeyDeep(item, needles)) return true;
    }
  }
  return false;
}

void main() {
  test(
    'connect subscribes then connects with hints, parses minted id, no key',
    () async {
      final h = _harness();
      addTearDown(() async {
        await h.client.dispose();
        h.fake.dispose();
      });

      final states = <SttSessionState>[];
      final sub = h.client.stateStream.listen(states.add);
      addTearDown(sub.cancel);

      final result = await h.client.connect(
        providerId: 'deepgram-transcription',
        model: 'nova-3',
        language: 'en-US',
      );

      expect(result, SttSessionState.connected);
      await _pump();
      expect(h.client.state, SttSessionState.connected);
      expect(h.client.sessionId, 'stt-minted-1');
      expect(h.client.providerId, 'deepgram-transcription');
      expect(h.client.model, 'nova-3');
      expect(states, <SttSessionState>[
        SttSessionState.connecting,
        SttSessionState.connected,
      ]);

      expect(h.calls.map((c) => c.$1), <String>[
        'event.subscribe',
        'stt_session.connect',
      ]);
      expect(h.calls[0].$2, <String, dynamic>{
        'topics': <String>['stt_session.frame'],
      });
      expect(h.calls[1].$2, <String, dynamic>{
        'providerId': 'deepgram-transcription',
        'model': 'nova-3',
        'language': 'en-US',
      });
      // No credential field anywhere in subscribe or connect payloads.
      for (final call in h.calls) {
        expect(
          _containsKeyDeep(call.$2, {'apiKey', 'api_key', 'key'}),
          isFalse,
        );
      }
    },
  );

  test('connect without hints omits optional keys', () async {
    final h = _harness();
    addTearDown(() async {
      await h.client.dispose();
      h.fake.dispose();
    });

    expect(await h.client.connect(), SttSessionState.connected);
    expect(h.calls.last.$1, 'stt_session.connect');
    expect(h.calls.last.$2, isEmpty);
  });

  test('connect reply without sessionId surfaces unavailable', () async {
    final h = _harness(includeSessionId: false);
    addTearDown(() async {
      await h.client.dispose();
      h.fake.dispose();
    });

    expect(await h.client.connect(), SttSessionState.unavailable);
    expect(h.client.unavailableReason, contains('sessionId'));
    expect(h.client.sessionId, isNull);
  });

  test('sendChunk base64-encodes PCM via stt_session.send', () async {
    final h = _harness();
    addTearDown(() async {
      await h.client.dispose();
      h.fake.dispose();
    });
    await h.client.connect();
    h.calls.clear();

    final pcm = Uint8List.fromList(<int>[1, 0, 2, 0, 255, 127]);
    expect(await h.client.sendChunk(pcm), isTrue);

    expect(h.calls, hasLength(1));
    expect(h.calls.single.$1, 'stt_session.send');
    expect(h.calls.single.$2, <String, dynamic>{
      'sessionId': 'stt-minted-1',
      'audio': base64Encode(pcm),
    });
  });

  test('send without a session returns false and issues no RPC', () async {
    final h = _harness();
    addTearDown(() async {
      await h.client.dispose();
      h.fake.dispose();
    });

    expect(await h.client.sendChunk(Uint8List.fromList(<int>[1, 2])), isFalse);
    expect(await h.client.sendAudio(''), isFalse);
    expect(h.calls, isEmpty);
  });

  test('frames are sessionId-filtered; interim/final/error parse', () async {
    final h = _harness();
    addTearDown(() async {
      await h.client.dispose();
      h.fake.dispose();
    });
    await h.client.connect();

    final frames = <SttSessionFrame>[];
    final sub = h.client.frames.listen(frames.add);
    addTearDown(sub.cancel);

    _injectFrame(
      h.fake,
      sessionId: 'stt-minted-1',
      kind: 'interim',
      text: 'hel',
    );
    _injectFrame(
      h.fake,
      sessionId: 'someone-else',
      kind: 'final',
      text: 'dropped',
    );
    _injectFrame(
      h.fake,
      sessionId: 'stt-minted-1',
      kind: 'final',
      text: 'hello',
    );
    _injectFrame(
      h.fake,
      sessionId: 'stt-minted-1',
      kind: 'error',
      text: '',
      error: 'provider stream closed',
    );
    // Wrong topic and unknown kind are dropped, never thrown.
    _injectFrame(
      h.fake,
      sessionId: 'stt-minted-1',
      kind: 'final',
      text: 'dropped',
      topic: EventTopic.liveSessionFrame,
    );
    _injectFrame(
      h.fake,
      sessionId: 'stt-minted-1',
      kind: 'bogus',
      text: 'dropped',
    );
    await _pump();
    await _pump();

    expect(frames, hasLength(3));
    expect(frames[0].kind, SttSessionFrameKind.interim);
    expect(frames[0].isInterim, isTrue);
    expect(frames[0].text, 'hel');
    expect(frames[0].seq, 7);
    expect(frames[0].tsMs, 1700000000200);
    expect(frames[1].kind, SttSessionFrameKind.final_);
    expect(frames[1].isFinal, isTrue);
    expect(frames[1].text, 'hello');
    expect(frames[2].isError, isTrue);
    expect(frames[2].error, 'provider stream closed');
    expect(frames[2].text, isEmpty);
  });

  test('wrong session id following a valid interim frame is dropped', () async {
    final h = _harness();
    addTearDown(() async {
      await h.client.dispose();
      h.fake.dispose();
    });
    await h.client.connect();

    final frames = <SttSessionFrame>[];
    final sub = h.client.frames.listen(frames.add);
    addTearDown(sub.cancel);

    _injectFrame(
      h.fake,
      sessionId: 'stt-minted-1',
      kind: 'interim',
      text: 'valid',
    );
    _injectFrame(
      h.fake,
      sessionId: 'someone-else',
      kind: 'interim',
      text: 'dropped',
    );
    await _pump();
    await _pump();

    expect(frames.map((f) => f.text), <String>['valid']);
    expect(frames.single.isInterim, isTrue);
    expect(h.client.state, SttSessionState.connected);
    expect(h.client.sessionId, 'stt-minted-1');
  });

  test('gated connect failure surfaces unavailable without throwing', () async {
    final h = _harness(connectOk: false);
    addTearDown(() async {
      await h.client.dispose();
      h.fake.dispose();
    });

    final states = <SttSessionState>[];
    final sub = h.client.stateStream.listen(states.add);
    addTearDown(sub.cancel);

    expect(await h.client.connect(), SttSessionState.unavailable);
    expect(h.client.state, SttSessionState.unavailable);
    expect(h.client.unavailableReason, 'stt disabled in test');
    expect(h.client.sessionId, isNull);
    await _pump();
    expect(states, <SttSessionState>[
      SttSessionState.connecting,
      SttSessionState.unavailable,
    ]);

    h.calls.clear();
    expect(await h.client.sendChunk(Uint8List.fromList(<int>[1])), isFalse);
    expect(h.calls, isEmpty);
  });

  test('offline client surfaces unavailable without throwing', () async {
    final fake = FakeChatClient(); // onCall null: call() throws notConnected.
    final client = SttSessionClient(client: fake);
    addTearDown(() async {
      await client.dispose();
      fake.dispose();
    });

    expect(await client.connect(), SttSessionState.unavailable);
    expect(client.unavailableReason, contains('no RPC handler'));
    expect(client.sessionId, isNull);
  });

  test('close issues stt_session.close then event.unsubscribe', () async {
    final h = _harness();
    addTearDown(() async {
      await h.client.dispose();
      h.fake.dispose();
    });
    await h.client.connect();
    h.calls.clear();

    await h.client.close();

    expect(h.calls.map((c) => c.$1), <String>[
      'stt_session.close',
      'event.unsubscribe',
    ]);
    expect(h.calls[0].$2, <String, dynamic>{'sessionId': 'stt-minted-1'});
    expect(h.calls[1].$2, <String, dynamic>{
      'topics': <String>['stt_session.frame'],
    });
    expect(h.client.state, SttSessionState.closed);
    expect(h.client.sessionId, isNull);

    // Late frames for the dead session are dropped after close.
    final frames = <SttSessionFrame>[];
    final sub = h.client.frames.listen(frames.add);
    addTearDown(sub.cancel);
    _injectFrame(
      h.fake,
      sessionId: 'stt-minted-1',
      kind: 'final',
      text: 'late',
    );
    await _pump();
    expect(frames, isEmpty);
  },);

  test('Closed stream isolates delayed final transcript', () async {
    final fake = FakeChatClient();
    var connects = 0;
    fake.onCall = (action, payload) {
      if (action == 'stt_session.connect') {
        connects++;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'sessionId': connects == 1 ? 'sess-a' : 'sess-b',
            'connected': true,
          },
        );
      }
      return RpcReply(
        action: action,
        ok: true,
        data: action == 'event.subscribe'
            ? <String, dynamic>{'topics': <String>[]}
            : <String, dynamic>{},
      );
    };
    final client = SttSessionClient(client: fake);
    addTearDown(() async {
      await client.dispose();
      fake.dispose();
    });

    await client.connect();
    expect(client.sessionId, 'sess-a');
    await client.close();
    await client.connect();
    expect(client.sessionId, 'sess-b');

    final frames = <SttSessionFrame>[];
    final sub = client.frames.listen(frames.add);
    addTearDown(sub.cancel);
    _injectFrame(fake, sessionId: 'sess-a', kind: 'final', text: 'stale-a');
    _injectFrame(fake, sessionId: 'sess-b', kind: 'final', text: 'fresh-b');
    await _pump();

    expect(frames.map((f) => f.sessionId), <String>['sess-b']);
    expect(frames.map((f) => f.text), <String>['fresh-b']);
    expect(frames.single.isFinal, isTrue);
  });

  test('close survives a failed close RPC (best-effort teardown)', () async {
    final h = _harness();
    addTearDown(() async {
      await h.client.dispose();
      h.fake.dispose();
    });
    await h.client.connect();

    final inner = h.fake.onCall;
    h.fake.onCall = (action, payload) {
      if (action == 'stt_session.close') {
        throw const DaemonClientException(
          kind: DaemonFailureKind.notConnected,
          message: 'socket gone',
        );
      }
      return inner!(action, payload);
    };

    await h.client.close();
    expect(h.client.state, SttSessionState.closed);
    expect(h.client.sessionId, isNull);
  });

  test('late send error after close does not flip state to unavailable',
      () async {
    final fake = _AsyncFakeChatClient();
    final syncHandler = _harness().fake.onCall;
    fake.onCall = syncHandler;
    final client = SttSessionClient(client: fake);
    addTearDown(() async {
      await client.dispose();
      fake.dispose();
    });
    await client.connect();

    final sendGate = Completer<RpcReply>();
    fake.asyncHandler = (action, payload) async {
      if (action == 'stt_session.send') return sendGate.future;
      // A thrown exception: exercises the non-reply failure path.
      if (action == 'stt_session.close') {
        throw const DaemonClientException(
          kind: DaemonFailureKind.transport,
          message: 'socket gone',
        );
      }
      return syncHandler!(action, payload);
    };

    final sending = client.sendAudio('QUJD');
    await client.close();
    expect(client.state, SttSessionState.closed);

    sendGate.completeError(
      const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'late send boom',
      ),
    );
    expect(await sending, isFalse);
    expect(client.state, SttSessionState.closed);
    expect(client.unavailableReason, isNull);
  });

  test('late send failure after restart does not touch the replacement',
      () async {
    final fake = _AsyncFakeChatClient();
    final syncHandler = _harness().fake.onCall;
    fake.onCall = syncHandler;
    final client = SttSessionClient(client: fake);
    addTearDown(() async {
      await client.dispose();
      fake.dispose();
    });
    await client.connect();

    final sendGate = Completer<RpcReply>();
    var sends = 0;
    fake.asyncHandler = (action, payload) async {
      if (action == 'stt_session.send' && ++sends == 1) {
        return sendGate.future;
      }
      return syncHandler!(action, payload);
    };

    final sending = client.sendAudio('QUJD');
    await client.close();
    expect(await client.connect(), SttSessionState.connected);
    expect(client.sessionId, 'stt-minted-1');

    // Error reply (not an exception) from the dead generation.
    sendGate.complete(
      const RpcReply(
        action: 'stt_session.send',
        ok: false,
        error: RpcError(code: 'rpc_error', message: 'late send error reply'),
      ),
    );
    expect(await sending, isFalse);
    expect(client.state, SttSessionState.connected);
    expect(client.sessionId, 'stt-minted-1');
    expect(client.unavailableReason, isNull);

    // The replacement's listener survived the old cleanup: its frames
    // still arrive.
    final frames = <SttSessionFrame>[];
    final sub = client.frames.listen(frames.add);
    addTearDown(sub.cancel);
    _injectFrame(
      fake,
      sessionId: 'stt-minted-1',
      kind: 'final',
      text: 'alive',
    );
    await _pump();
    expect(frames.single.text, 'alive');
  });

  test('close during connect releases the minted id, state stays closed',
      () async {
    final fake = _AsyncFakeChatClient();
    final calls = <(String, Map<String, dynamic>?)>[];
    final connectGate = Completer<RpcReply>();
    String? mintedOnRelease;
    fake.asyncHandler = (action, payload) async {
      calls.add((action, payload));
      if (action == 'stt_session.connect') return connectGate.future;
      if (action == 'stt_session.close') mintedOnRelease = payload?['sessionId'] as String?;
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    final client = SttSessionClient(client: fake);
    addTearDown(() async {
      await client.dispose();
      fake.dispose();
    });

    final connecting = client.connect();
    await _pump();
    await client.close();
    expect(client.state, SttSessionState.closed);

    connectGate.complete(
      const RpcReply(
        action: 'stt_session.connect',
        ok: true,
        data: <String, dynamic>{'sessionId': 'late-minted'},
      ),
    );
    expect(await connecting, SttSessionState.closed);
    expect(mintedOnRelease, 'late-minted');
    expect(client.state, SttSessionState.closed);
    expect(client.sessionId, isNull);
    expect(
      calls.where((c) => c.$1 == 'stt_session.close').map((c) => c.$2?['sessionId']),
      <String?>['late-minted'],
    );
  });
}
