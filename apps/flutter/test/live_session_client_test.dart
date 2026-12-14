// SPDX-License-Identifier: GPL-3.0-or-later
//
// Live-session relay client tests over the in-memory ScriptedTransport.
// Same handshake discipline as daemon_client_test.dart: auth first, then
// core.status, then the per-socket event subscriptions the client issues.

import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/live_session_client.dart';

import 'support/fakes.dart';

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
  _Harness(this.transport, this.client, this.relay);

  final ScriptedTransport transport;
  final DaemonClient client;
  final LiveSessionRelayClient relay;
}

Future<_Harness> _connectedHarness() async {
  final transport = ScriptedTransport();
  final client = DaemonClient(
    transportFactory: () => transport,
    authTimeout: const Duration(seconds: 2),
    rpcTimeout: const Duration(seconds: 2),
  );
  final relay = LiveSessionRelayClient(client: client);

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

  // Answer the four per-socket event.subscribe calls the client issues on
  // connect, so no pending reply leaks into the relay assertions.
  for (var i = 0; i < 4; i++) {
    await _pump();
    final frame = jsonDecode(transport.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'event.subscribe');
    transport.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'event.subscribe',
        'ok': true,
        'data': <String, dynamic>{'topics': <String>[]},
        'id': frame['id'],
      }),
    );
  }
  await _pump();
  transport.sent.clear();

  return _Harness(transport, client, relay);
}

/// Answers the next RPC the relay issues, echoing its correlation id.
Future<Map<String, dynamic>> _answerNext(
  ScriptedTransport transport, {
  required bool ok,
  Map<String, dynamic>? data,
  String code = 'rpc_actions_disabled',
  String message = 'live_session relay disabled',
}) async {
  await _pump();
  final frame = jsonDecode(transport.sent.last) as Map<String, dynamic>;
  transport.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': frame['action'],
      'ok': ok,
      if (data != null) 'data': data,
      if (!ok) 'error': <String, dynamic>{'code': code, 'message': message},
      'id': frame['id'],
    }),
  );
  await _pump();
  return frame;
}

void _injectLiveFrame(
  ScriptedTransport transport,
  String sessionId,
  String message,
) {
  transport.receive(
    jsonEncode(<String, dynamic>{
      'type': 'event',
      'topic': 'live_session.frame',
      'data': <String, dynamic>{
        'sessionId': sessionId,
        'message': message,
        'seq': 7,
        'ts_ms': 1700000000200,
      },
    }),
  );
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
  group('buildLiveSetupMessage', () {
    test('mirrors the TS Bidi setup shape with mandatory AUDIO modality', () {
      final setup = buildLiveSetupMessage(
        voiceName: 'Kore',
        systemPrompt: 'You are Aria.',
        functionDeclarations: <Map<String, dynamic>>[
          <String, dynamic>{'name': 'ping'},
        ],
        isGroundingEnabled: true,
      );

      expect(setup, <String, dynamic>{
        'setup': <String, dynamic>{
          'model': kGeminiLiveModel,
          'generationConfig': <String, dynamic>{
            'responseModalities': <String>['AUDIO'],
            'speechConfig': <String, dynamic>{
              'voiceConfig': <String, dynamic>{
                'prebuiltVoiceConfig': <String, dynamic>{'voiceName': 'Kore'},
              },
            },
          },
          'tools': <dynamic>[
            <String, dynamic>{
              'functionDeclarations': <dynamic>[
                <String, dynamic>{'name': 'ping'},
              ],
            },
            <String, dynamic>{'google_search': <String, dynamic>{}},
          ],
          'historyConfig': <String, dynamic>{
            'initialHistoryInClientContent': true,
          },
          'systemInstruction': <String, dynamic>{
            'parts': <dynamic>[
              <String, dynamic>{'text': 'You are Aria.'},
            ],
          },
        },
      });
    });

    test('defaults keep AUDIO and omit tools when nothing is declared', () {
      final setup = buildLiveSetupMessage();
      final inner = setup['setup'] as Map<String, dynamic>;

      expect(inner['model'], kGeminiLiveModel);
      expect(
        (inner['generationConfig']
            as Map<String, dynamic>)['responseModalities'],
        <String>['AUDIO'],
      );
      expect(inner.containsKey('tools'), isFalse);
    });
  });

  test(
    'connect subscribes then connects with sessionId+setup and no key field',
    () async {
      final h = await _connectedHarness();
      addTearDown(() async {
        await h.relay.dispose();
        h.client.dispose();
      });

      final setup = buildLiveSetupMessage(systemPrompt: 'You are Aria.');
      final states = <LiveSessionState>[];
      final sub = h.relay.stateStream.listen(states.add);
      addTearDown(sub.cancel);

      final connecting = h.relay.connect(
        setup: setup,
        sessionId: 'sess-fixed-1',
      );
      final subscribeFrame = await _answerNext(
        h.transport,
        ok: true,
        data: <String, dynamic>{
          'topics': <String>['live_session.frame'],
        },
      );
      expect(subscribeFrame['action'], 'event.subscribe');
      expect(subscribeFrame['payload'], <String, dynamic>{
        'topics': <String>['live_session.frame'],
      });

      final connectFrame = await _answerNext(
        h.transport,
        ok: true,
        data: <String, dynamic>{'sessionId': 'sess-fixed-1', 'connected': true},
      );
      expect(await connecting, LiveSessionState.connected);
      expect(h.relay.state, LiveSessionState.connected);
      expect(h.relay.sessionId, 'sess-fixed-1');
      expect(states, <LiveSessionState>[
        LiveSessionState.connecting,
        LiveSessionState.connected,
      ]);

      expect(connectFrame['type'], 'rpc');
      expect(connectFrame['action'], 'live_session.connect');
      expect(connectFrame['payload'], <String, dynamic>{
        'sessionId': 'sess-fixed-1',
        'setup': setup,
      });
      // No credential field anywhere in subscribe or connect payloads.
      expect(
        _containsKeyDeep(subscribeFrame['payload'], {
          'apiKey',
          'api_key',
          'key',
        }),
        isFalse,
      );
      expect(
        _containsKeyDeep(connectFrame['payload'], {'apiKey', 'api_key', 'key'}),
        isFalse,
      );
      expect(connectFrame.toString(), isNot(contains('apiKey')));
    },
  );

  test('connect mints a session id when none is injected', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      await h.relay.dispose();
      h.client.dispose();
    });

    final connecting = h.relay.connect(setup: buildLiveSetupMessage());
    await _answerNext(h.transport, ok: true);
    final connectFrame = await _answerNext(
      h.transport,
      ok: true,
      data: <String, dynamic>{'connected': true},
    );
    expect(await connecting, LiveSessionState.connected);

    final payload = connectFrame['payload'] as Map<String, dynamic>;
    expect(payload['sessionId'], isA<String>());
    expect((payload['sessionId'] as String).isNotEmpty, isTrue);
    expect(h.relay.sessionId, payload['sessionId']);
  });

  test('frames are filtered by sessionId and reach the stream', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      await h.relay.dispose();
      h.client.dispose();
    });

    final connecting = h.relay.connect(sessionId: 'sess-frames');
    await _answerNext(h.transport, ok: true);
    await _answerNext(h.transport, ok: true);
    await connecting;

    final frames = <LiveSessionFrame>[];
    final sub = h.relay.frames.listen(frames.add);
    addTearDown(sub.cancel);

    _injectLiveFrame(h.transport, 'sess-frames', '{"setupComplete":{}}');
    _injectLiveFrame(h.transport, 'someone-else', '{"setupComplete":{}}');
    _injectLiveFrame(h.transport, 'sess-frames', '{"turnComplete":{}}');
    await _pump();
    await _pump();

    expect(frames, hasLength(2));
    expect(frames.first.sessionId, 'sess-frames');
    expect(frames.first.message, '{"setupComplete":{}}');
    expect(frames.first.seq, 7);
    expect(frames.first.tsMs, 1700000000200);
    expect(frames.last.message, '{"turnComplete":{}}');
  });

  test('inlineData PCM chunks decode onto pcmChunks at 24 kHz', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      await h.relay.dispose();
      h.client.dispose();
    });

    final connecting = h.relay.connect(sessionId: 'sess-pcm');
    await _answerNext(h.transport, ok: true);
    await _answerNext(h.transport, ok: true);
    await connecting;

    final chunks = <LivePcmChunk>[];
    final sub = h.relay.pcmChunks.listen(chunks.add);
    addTearDown(sub.cancel);

    final pcm = Uint8List.fromList(<int>[0, 0, 255, 127, 0, 128]);
    final message = jsonEncode(<String, dynamic>{
      'serverContent': <String, dynamic>{
        'modelTurn': <String, dynamic>{
          'parts': <dynamic>[
            <String, dynamic>{'text': 'hi'},
            <String, dynamic>{
              'inlineData': <String, dynamic>{
                'mimeType': 'audio/pcm;rate=24000',
                'data': base64Encode(pcm),
              },
            },
            <String, dynamic>{
              'inlineData': <String, dynamic>{
                'mimeType': 'image/png',
                'data': base64Encode(pcm),
              },
            },
          ],
        },
      },
    });
    _injectLiveFrame(h.transport, 'sess-pcm', message);
    _injectLiveFrame(h.transport, 'sess-pcm', 'not json at all');
    await _pump();
    await _pump();

    expect(chunks, hasLength(1));
    expect(chunks.single.bytes, pcm);
    expect(chunks.single.sampleRate, 24000);
  });

  test('Turn completion preserves interleaved audio order', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      await h.relay.dispose();
      h.client.dispose();
    });

    final connecting = h.relay.connect(sessionId: 'sess-order');
    await _answerNext(h.transport, ok: true);
    await _answerNext(h.transport, ok: true);
    await connecting;

    final events = <String>[];
    final frameSub = h.relay.frames.listen(
      (f) => events.add('frame:${f.message}'),
    );
    addTearDown(frameSub.cancel);
    final pcmSub = h.relay.pcmChunks.listen(
      (c) => events.add('pcm:${c.bytes.join(',')}'),
    );
    addTearDown(pcmSub.cancel);

    String audioFrame(List<int> bytes) => jsonEncode(<String, dynamic>{
      'serverContent': <String, dynamic>{
        'modelTurn': <String, dynamic>{
          'parts': <dynamic>[
            <String, dynamic>{
              'inlineData': <String, dynamic>{
                'mimeType': 'audio/pcm;rate=24000',
                'data': base64Encode(Uint8List.fromList(bytes)),
              },
            },
          ],
        },
      },
    });

    _injectLiveFrame(h.transport, 'sess-order', audioFrame(<int>[1]));
    _injectLiveFrame(h.transport, 'sess-order', '{"turnComplete":{}}');
    _injectLiveFrame(h.transport, 'sess-order', audioFrame(<int>[2]));
    await _pump();
    await _pump();

    expect(events, <String>[
      'frame:${audioFrame(<int>[1])}',
      'pcm:1',
      'frame:{"turnComplete":{}}',
      'frame:${audioFrame(<int>[2])}',
      'pcm:2',
    ]);
  });

  test('send forwards verbatim JSON via live_session.send', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      await h.relay.dispose();
      h.client.dispose();
    });

    final connecting = h.relay.connect(sessionId: 'sess-send');
    await _answerNext(h.transport, ok: true);
    await _answerNext(h.transport, ok: true);
    await connecting;
    h.transport.sent.clear();

    const message = '{"realtimeInput":{"text":"hello"}}';
    final sending = h.relay.send(message);
    final frame = await _answerNext(
      h.transport,
      ok: true,
      data: <String, dynamic>{'sessionId': 'sess-send', 'sent': true},
    );

    expect(await sending, isTrue);
    expect(frame['action'], 'live_session.send');
    expect(frame['payload'], <String, dynamic>{
      'sessionId': 'sess-send',
      'message': message,
    });
  });

  test('send without a session returns false and issues no RPC', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      await h.relay.dispose();
      h.client.dispose();
    });

    expect(await h.relay.send('{}'), isFalse);
    expect(h.transport.sent, isEmpty);
  });

  test('gated connect failure surfaces unavailable without throwing', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      await h.relay.dispose();
      h.client.dispose();
    });

    final states = <LiveSessionState>[];
    final sub = h.relay.stateStream.listen(states.add);
    addTearDown(sub.cancel);

    final connecting = h.relay.connect(sessionId: 'sess-gated');
    await _answerNext(h.transport, ok: true);
    await _answerNext(
      h.transport,
      ok: false,
      code: 'rpc_actions_disabled',
      message: 'rpc actions are disabled',
    );

    expect(await connecting, LiveSessionState.unavailable);
    expect(h.relay.state, LiveSessionState.unavailable);
    expect(h.relay.unavailableReason, 'rpc actions are disabled');
    expect(h.relay.sessionId, isNull);
    expect(states, <LiveSessionState>[
      LiveSessionState.connecting,
      LiveSessionState.unavailable,
    ]);

    // A failed send afterwards also stays fail-soft and issues no RPC.
    h.transport.sent.clear();
    expect(await h.relay.send('{}'), isFalse);
    expect(h.transport.sent, isEmpty);
  });

  test('not-connected daemon surfaces unavailable without throwing', () async {
    final transport = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => transport,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    final relay = LiveSessionRelayClient(client: client);
    addTearDown(() async {
      await relay.dispose();
      client.dispose();
    });

    // No client.connect(): call() throws notConnected; the relay must not.
    expect(
      await relay.connect(sessionId: 'sess-offline'),
      LiveSessionState.unavailable,
    );
    expect(relay.unavailableReason, contains('Not connected'));
    expect(relay.sessionId, isNull);
  });

  test('late connect closes only its old id after restart', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      h.client.dispose();
      await h.relay.dispose();
    });
    final old = h.relay.connect(sessionId: 'old');
    await _answerNext(h.transport, ok: true);
    final pending = jsonDecode(h.transport.sent.last) as Map<String, dynamic>;
    expect(pending['action'], 'live_session.connect');
    final closing = h.relay.close();
    expect(h.relay.sessionId, isNull);
    await _answerNext(h.transport, ok: true);
    await _answerNext(h.transport, ok: true);
    await closing;

    final replacement = h.relay.connect(sessionId: 'new');
    await _answerNext(h.transport, ok: true);
    await _answerNext(h.transport, ok: true);
    expect(await replacement, LiveSessionState.connected);
    h.transport.sent.clear();
    h.transport.receive(jsonEncode({
      'type': 'rpc', 'action': pending['action'], 'id': pending['id'],
      'ok': true, 'data': {'sessionId': 'old'},
    }));
    final cleanup = await _answerNext(h.transport, ok: true);
    expect(cleanup['action'], 'live_session.close');
    expect(cleanup['payload'], {'sessionId': 'old'});
    expect(await old, LiveSessionState.closed);
    expect(h.transport.sent, hasLength(1));
    expect(h.relay.sessionId, 'new');
    expect(h.relay.state, LiveSessionState.connected);
    final next = h.relay.frames.first;
    _injectLiveFrame(h.transport, 'new', '{}');
    expect((await next).sessionId, 'new');
  });

  test('old close reply cannot unsubscribe a replacement', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      h.client.dispose();
      await h.relay.dispose();
    });
    final first = h.relay.connect(sessionId: 'first');
    await _answerNext(h.transport, ok: true);
    await _answerNext(h.transport, ok: true);
    await first;
    final closing = h.relay.close();
    await _pump();
    final pending = jsonDecode(h.transport.sent.last) as Map<String, dynamic>;
    expect(pending['action'], 'live_session.close');
    final restart = h.relay.connect(sessionId: 'next');
    await _answerNext(h.transport, ok: true);
    await _answerNext(h.transport, ok: true);
    await restart;
    h.transport.sent.clear();
    h.transport.receive(jsonEncode({
      'type': 'rpc', 'action': pending['action'], 'id': pending['id'],
      'ok': true, 'data': <String, dynamic>{},
    }));
    await closing;
    expect(h.transport.sent, isEmpty);
    expect(h.relay.sessionId, 'next');
    expect(h.relay.state, LiveSessionState.connected);
  });
  test('close issues live_session.close then event.unsubscribe', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      await h.relay.dispose();
      h.client.dispose();
    });

    final connecting = h.relay.connect(sessionId: 'sess-close');
    await _answerNext(h.transport, ok: true);
    await _answerNext(h.transport, ok: true);
    await connecting;
    h.transport.sent.clear();

    final closing = h.relay.close();
    final closeFrame = await _answerNext(
      h.transport,
      ok: true,
      data: <String, dynamic>{'sessionId': 'sess-close', 'existed': true},
    );
    final unsubFrame = await _answerNext(h.transport, ok: true);
    await closing;

    expect(closeFrame['action'], 'live_session.close');
    expect(closeFrame['payload'], <String, dynamic>{'sessionId': 'sess-close'});
    expect(unsubFrame['action'], 'event.unsubscribe');
    expect(unsubFrame['payload'], <String, dynamic>{
      'topics': <String>['live_session.frame'],
    });
    expect(h.relay.state, LiveSessionState.closed);
    expect(h.relay.sessionId, isNull);

    // Late frames for the dead session are dropped after close.
    final frames = <LiveSessionFrame>[];
    final sub = h.relay.frames.listen(frames.add);
    addTearDown(sub.cancel);
    _injectLiveFrame(h.transport, 'sess-close', '{"setupComplete":{}}');
    await _pump();
    expect(frames, isEmpty);
  });

  test('close survives a failed close RPC (best-effort teardown)', () async {
    final h = await _connectedHarness();
    addTearDown(() async {
      await h.relay.dispose();
      h.client.dispose();
    });

    final connecting = h.relay.connect(sessionId: 'sess-close-fail');
    await _answerNext(h.transport, ok: true);
    await _answerNext(h.transport, ok: true);
    await connecting;
    h.transport.sent.clear();

    final closing = h.relay.close();
    await _answerNext(h.transport, ok: false, message: 'boom');
    await _answerNext(h.transport, ok: true);
    await closing;

    expect(h.relay.state, LiveSessionState.closed);
    expect(h.relay.sessionId, isNull);
  });
}
