// SPDX-License-Identifier: MIT
//
// Deterministic unit tests for SttSessionClient over the in-memory
// ScriptedTransport. No socket, no daemon, no real network.

import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/stt_session_client.dart';

import '../support/fakes.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

final Map<String, dynamic> _healthyCore = <String, dynamic>{
  'app': 'anima-daemon',
  'version': '0.1.0',
  'coreAvailable': true,
  'storeAvailable': true,
  'storeHealth': 'ok',
  'protocol': 'airi-channel/1',
  'sessionCount': 0,
  'messageCount': 0,
};

class _Harness {
  _Harness(this.transport, this.client, this.stt);

  final ScriptedTransport transport;
  final DaemonClient client;
  final SttSessionClient stt;
}

/// Connects the daemon client (auth + core.status), without touching STT.
/// Each test then drives stt.connect() and answers its event.subscribe +
/// stt_session.connect RPCs in order.
Future<_Harness> _connectedHarness() async {
  final transport = ScriptedTransport();
  final client = DaemonClient(
    transportFactory: () => transport,
    authTimeout: const Duration(seconds: 2),
    rpcTimeout: const Duration(seconds: 2),
  );
  final stt = SttSessionClient(client: client);

  final connecting = client.connect(const ConnectionSettings(authToken: 'tok'));
  await _pump();
  transport.receive('{"type":"auth","ok":true}');
  await _pump();
  final probe = jsonDecode(transport.sent[1]) as Map<String, dynamic>;
  transport.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'core.status',
      'ok': true,
      'data': _healthyCore,
      'id': probe['id'],
    }),
  );
  await connecting;
  transport.sent.clear();

  return _Harness(transport, client, stt);
}

/// Answer the pending event.subscribe RPC on [transport], then return the
/// next pending RPC (stt_session.connect) frame for the caller to answer.
Future<Map<String, dynamic>> _answerSubscribeThenConnect(
  ScriptedTransport transport,
) async {
  await _pump();
  final subscribe = jsonDecode(transport.sent.last) as Map<String, dynamic>;
  expect(subscribe['action'], 'event.subscribe');
  expect(subscribe['payload']['topics'], <String>['stt_session.frame']);
  transport.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'event.subscribe',
      'ok': true,
      'data': <String, dynamic>{'topics': <String>[]},
      'id': subscribe['id'],
    }),
  );
  await _pump();
  return jsonDecode(transport.sent.last) as Map<String, dynamic>;
}

void _injectSttFrame(
  ScriptedTransport transport,
  String sessionId, {
  String kind = 'interim',
  String? text,
  String? error,
  int seq = 1,
  int tsMs = 1700000000200,
}) {
  transport.receive(
    jsonEncode(<String, dynamic>{
      'type': 'event',
      'topic': 'stt_session.frame',
      'data': <String, dynamic>{
        'sessionId': sessionId,
        'kind': kind,
        'text': text,
        'error': error,
        'seq': seq,
        'ts_ms': tsMs,
      },
    }),
  );
}

void main() {
  test('connect subscribes to stt_session.frame and opens a daemon-minted session',
      () async {
    final harness = await _connectedHarness();
    final stt = harness.stt;
    final transport = harness.transport;

    final result = stt.connect();
    final connectFrame = await _answerSubscribeThenConnect(transport);

    transport.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt_session.connect',
        'ok': true,
        'data': <String, dynamic>{
          'sessionId': 'stt-42',
          'providerId': 'deepgram',
          'model': 'nova-2',
        },
        'id': connectFrame['id'],
      }),
    );
    await _pump();

    expect(await result, SttSessionState.connected);
    expect(stt.state, SttSessionState.connected);
    expect(stt.sessionId, 'stt-42');
    expect(stt.providerId, 'deepgram');
    expect(stt.model, 'nova-2');
    expect(stt.unavailableReason, isNull);
  });

  test('connect failure transitions to unavailable and never throws',
      () async {
    final harness = await _connectedHarness();
    final stt = harness.stt;
    final transport = harness.transport;

    final result = stt.connect();
    final connectFrame = await _answerSubscribeThenConnect(transport);

    transport.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt_session.connect',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'rpc_actions_disabled',
          'message': 'gateway actions disabled',
        },
        'id': connectFrame['id'],
      }),
    );

    expect(await result, SttSessionState.unavailable);
    expect(stt.state, SttSessionState.unavailable);
    expect(stt.unavailableReason, 'gateway actions disabled');
    expect(stt.sessionId, isNull);
  });

  test('sendChunk forwards base64 PCM and returns true while connected',
      () async {
    final harness = await _connectedHarness();
    final stt = harness.stt;
    final transport = harness.transport;

    final result = stt.connect();
    final connectFrame = await _answerSubscribeThenConnect(transport);
    transport.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt_session.connect',
        'ok': true,
        'data': <String, dynamic>{'sessionId': 'stt-42'},
        'id': connectFrame['id'],
      }),
    );
    await _pump();
    await result;

    expect(stt.state, SttSessionState.connected);
    final pcm = Uint8List.fromList(<int>[0x00, 0x01, 0x02, 0x03]);
    final sendFuture = stt.sendChunk(pcm);
    await _pump();
    final sendFrame = jsonDecode(transport.sent.last) as Map<String, dynamic>;
    expect(sendFrame['action'], 'stt_session.send');
    expect(sendFrame['payload']['sessionId'], 'stt-42');
    expect(sendFrame['payload']['audio'], base64Encode(pcm));
    transport.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt_session.send',
        'ok': true,
        'data': <String, dynamic>{},
        'id': sendFrame['id'],
      }),
    );
    expect(await sendFuture, isTrue);
  });

  test('sendChunk returns false when not connected and sends nothing',
      () async {
    final harness = await _connectedHarness();
    final stt = harness.stt;
    final transport = harness.transport;

    expect(await stt.sendChunk(Uint8List.fromList(<int>[1, 2, 3])), isFalse);
    expect(transport.sent, isEmpty);
    expect(stt.state, SttSessionState.idle);
  });

  test('interim and final frames flow through; error frames become final with error text',
      () async {
    final harness = await _connectedHarness();
    final stt = harness.stt;
    final transport = harness.transport;

    final result = stt.connect();
    final connectFrame = await _answerSubscribeThenConnect(transport);
    transport.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt_session.connect',
        'ok': true,
        'data': <String, dynamic>{'sessionId': 'stt-42'},
        'id': connectFrame['id'],
      }),
    );
    await _pump();
    await result;

    final frames = <SttSessionFrame>[];
    stt.frames.listen(frames.add);

    _injectSttFrame(transport, 'stt-42', kind: 'interim', text: 'he', seq: 1);
    _injectSttFrame(transport, 'stt-42', kind: 'final', text: 'hello', seq: 2);
    _injectSttFrame(
      transport,
      'stt-42',
      kind: 'error',
      error: 'audio too loud',
      seq: 3,
    );
    // Other-session frames are ignored.
    _injectSttFrame(transport, 'other', kind: 'final', text: 'nope', seq: 9);
    await _pump();

    expect(frames, hasLength(3));
    expect(frames[0].isInterim, isTrue);
    expect(frames[0].text, 'he');
    expect(frames[0].error, isNull);
    expect(frames[1].isFinal, isTrue);
    expect(frames[1].text, 'hello');
    expect(frames[1].error, isNull);
    expect(frames[2].isFinal, isTrue);
    expect(frames[2].error, 'audio too loud');
    expect(frames[2].text, '');
  });

  test('close sends stt_session.close then event.unsubscribe and ends closed',
      () async {
    final harness = await _connectedHarness();
    final stt = harness.stt;
    final transport = harness.transport;

    final result = stt.connect();
    final connectFrame = await _answerSubscribeThenConnect(transport);
    transport.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt_session.connect',
        'ok': true,
        'data': <String, dynamic>{'sessionId': 'stt-42'},
        'id': connectFrame['id'],
      }),
    );
    await _pump();
    await result;
    expect(stt.state, SttSessionState.connected);
    transport.sent.clear();

    final closeFuture = stt.close();
    // Right after close() is called, only stt_session.close is on the wire.
    expect(transport.sent, hasLength(1));
    final closeFrame = jsonDecode(transport.sent.last) as Map<String, dynamic>;
    expect(closeFrame['action'], 'stt_session.close');
    expect(closeFrame['payload']['sessionId'], 'stt-42');

    // Answer the close reply; close then issues event.unsubscribe.
    transport.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stt_session.close',
        'ok': true,
        'data': <String, dynamic>{},
        'id': closeFrame['id'],
      }),
    );
    await _pump();
    expect(transport.sent, hasLength(2));
    final unsubFrame = jsonDecode(transport.sent.last) as Map<String, dynamic>;
    expect(unsubFrame['action'], 'event.unsubscribe');
    expect(unsubFrame['payload']['topics'], <String>['stt_session.frame']);

    transport.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'event.unsubscribe',
        'ok': true,
        'data': <String, dynamic>{},
        'id': unsubFrame['id'],
      }),
    );
    await closeFuture;

    expect(stt.state, SttSessionState.closed);
    expect(stt.sessionId, isNull);
  });
}
