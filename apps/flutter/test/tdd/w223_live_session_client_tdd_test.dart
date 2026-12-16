// SPDX-License-Identifier: MIT
//
// W223 TDD sweep for LiveSessionRelayClient (live_session_client.dart):
// double-start early return (189), empty/whitespace sendText trim (247),
// !reply.ok error state/message on connect (256-257,263) and send
// (send !ok branch), generation guard on send, wrong-topic (325) and
// null-id (327) event guards, malformed decoded/parts guards
// (355 non-Map, 361 non-List, 364 non-Map part, 370 empty data,
// 375 catch non-base64, 378 empty bytes) with valid parts processed.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/live_session_client.dart';

import '../support/fakes.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

/// FakeChatClient whose subscribe RPC can be gated on a Completer so a
/// second connect() lands while the first is still in `connecting`.
/// The base FakeChatClient.onCall is synchronous; this override records
/// calls and can defer the event.subscribe reply.
class _GatedFakeClient extends FakeChatClient {
  final List<String> calls = <String>[];
  final List<Map<String, dynamic>?> payloads = <Map<String, dynamic>?>[];
  Completer<RpcReply>? subscribeGate;
  RpcReply Function(String action, Map<String, dynamic>? payload)? replyFor;

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add(action);
    payloads.add(payload);
    if (action == 'event.subscribe') {
      final gate = subscribeGate;
      if (gate != null) return gate.future;
    }
    final handler = replyFor;
    if (handler != null) return handler(action, payload);
    return RpcReply(
      action: action,
      ok: true,
      data: const <String, dynamic>{},
    );
  }

  void emit(GatewayEventFrame event) => emitEvent(event);
}

RpcReply _ok(String action, [Object? data]) =>
    RpcReply(action: action, ok: true, data: data);

RpcReply _err(String action, String message, {String code = 'rpc_error'}) =>
    RpcReply(
      action: action,
      ok: false,
      error: RpcError(code: code, message: message),
    );

Future<LiveSessionRelayClient> _connectedRelay(
  _GatedFakeClient client, {
  String sessionId = 'sess-w223',
}) async {
  final relay = LiveSessionRelayClient(client: client);
  final state = await relay.connect(sessionId: sessionId);
  expect(state, LiveSessionState.connected);
  expect(relay.state, LiveSessionState.connected);
  expect(relay.sessionId, sessionId);
  return relay;
}

void main() {
  group('double-start returns current state without second RPC pair', () {
    test('second connect while connected returns connected, no new RPC', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      client.calls.clear();
      client.payloads.clear();

      final again = await relay.connect(sessionId: 'sess-other');
      expect(again, LiveSessionState.connected);
      expect(relay.state, LiveSessionState.connected);
      expect(relay.sessionId, 'sess-w223');
      expect(client.calls, isEmpty);
    });

    test('second connect while connecting returns connecting, no new RPC', () async {
      final client = _GatedFakeClient();
      client.subscribeGate = Completer<RpcReply>();
      final relay = LiveSessionRelayClient(client: client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });

      final first = relay.connect(sessionId: 'sess-first');
      await _pump();
      expect(relay.state, LiveSessionState.connecting);
      expect(client.calls, ['event.subscribe']);

      final second = await relay.connect(sessionId: 'sess-second');
      expect(second, LiveSessionState.connecting);
      expect(relay.state, LiveSessionState.connecting);
      expect(relay.sessionId, 'sess-first');
      // Only the first subscribe was issued; no second subscribe/connect.
      expect(client.calls, ['event.subscribe']);

      client.subscribeGate!.complete(_ok('event.subscribe'));
      client.subscribeGate = null;
      expect(await first, LiveSessionState.connected);
      expect(relay.sessionId, 'sess-first');
      expect(client.calls, ['event.subscribe', 'live_session.connect']);
    });
  });

  group('sendText trim: empty/whitespace returns false with no RPC', () {
    test('empty, spaces, tabs/newlines send returns false, state unchanged', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      client.calls.clear();

      expect(await relay.send(''), isFalse);
      expect(await relay.send('   '), isFalse);
      expect(await relay.send('\t\n '), isFalse);
      expect(client.calls, isEmpty);
      expect(relay.state, LiveSessionState.connected);
      expect(relay.sessionId, 'sess-w223');
      expect(relay.unavailableReason, isNull);
    });

    test('whitespace-padded non-blank forwards verbatim (not trimmed)', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      client.calls.clear();
      client.payloads.clear();

      expect(await relay.send('  hi  '), isTrue);
      expect(client.calls, ['live_session.send']);
      expect(client.payloads.single, <String, dynamic>{
        'sessionId': 'sess-w223',
        'message': '  hi  ',
      });
      expect(relay.state, LiveSessionState.connected);
    });
  });

  group('!reply.ok surfaces unavailable with exact reason, never throws', () {
    test('connect !ok lands unavailable with reply message, session cleared', () async {
      final client = _GatedFakeClient();
      client.replyFor = (action, payload) {
        if (action == 'event.subscribe') return _ok(action);
        if (action == 'live_session.connect') {
          return _err(action, 'Google key missing on daemon',
              code: 'no_google_key');
        }
        return _ok(action);
      };
      final relay = LiveSessionRelayClient(client: client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final states = <LiveSessionState>[];
      final sub = relay.stateStream.listen(states.add);
      addTearDown(sub.cancel);

      final result = await relay.connect(sessionId: 'sess-denied');
      // Broadcast state events are delivered async; let unavailable arrive.
      await _pump();
      expect(result, LiveSessionState.unavailable);
      expect(relay.state, LiveSessionState.unavailable);
      expect(relay.unavailableReason, 'Google key missing on daemon');
      expect(relay.sessionId, isNull);
      expect(states, <LiveSessionState>[
        LiveSessionState.connecting,
        LiveSessionState.unavailable,
      ]);
      expect(client.calls, ['event.subscribe', 'live_session.connect']);
    });

    test('connect !ok with null error uses fallback message', () async {
      final client = _GatedFakeClient();
      client.replyFor = (action, payload) {
        if (action == 'event.subscribe') return _ok(action);
        if (action == 'live_session.connect') {
          return RpcReply(action: action, ok: false);
        }
        return _ok(action);
      };
      final relay = LiveSessionRelayClient(client: client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });

      expect(await relay.connect(sessionId: 'sess-fallback'),
          LiveSessionState.unavailable);
      expect(relay.unavailableReason, 'live_session.connect failed.');
      expect(relay.sessionId, isNull);
    });

    test('subscribe !ok lands unavailable and never issues connect RPC', () async {
      final client = _GatedFakeClient();
      client.replyFor = (action, payload) {
        if (action == 'event.subscribe') {
          return _err(action, 'subscribe denied', code: 'rpc_actions_disabled');
        }
        return _ok(action);
      };
      final relay = LiveSessionRelayClient(client: client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });

      expect(await relay.connect(sessionId: 'sess-sub'),
          LiveSessionState.unavailable);
      expect(relay.unavailableReason, 'subscribe denied');
      expect(relay.sessionId, isNull);
      expect(client.calls, ['event.subscribe']);
    });

    test('send !ok returns false and transitions to unavailable', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      client.replyFor = (action, payload) {
        if (action == 'live_session.send') {
          return _err(action, 'relay socket closed', code: 'gone');
        }
        return _ok(action);
      };
      client.calls.clear();

      expect(await relay.send('{"text":"hi"}'), isFalse);
      expect(relay.state, LiveSessionState.unavailable);
      expect(relay.unavailableReason, 'relay socket closed');
      expect(relay.sessionId, isNull);
      expect(client.calls, ['live_session.send']);

      // Afterwards send is inert: no session, no RPC.
      expect(await relay.send('{"text":"again"}'), isFalse);
      expect(client.calls, ['live_session.send']);
    });

    test('send !ok with null error uses send fallback message', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      client.replyFor = (action, payload) {
        if (action == 'live_session.send') {
          return RpcReply(action: action, ok: false);
        }
        return _ok(action);
      };

      expect(await relay.send('{}'), isFalse);
      expect(relay.state, LiveSessionState.unavailable);
      expect(relay.unavailableReason, 'live_session.send failed.');
    });

    test('send RPC throw (DaemonClientException) -> unavailable with its message', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      client.replyFor = (action, payload) {
        if (action == 'live_session.send') {
          throw const DaemonClientException(
            kind: DaemonFailureKind.transport,
            message: 'socket write failed',
          );
        }
        return _ok(action);
      };

      expect(await relay.send('{}'), isFalse);
      expect(relay.state, LiveSessionState.unavailable);
      expect(relay.unavailableReason, 'socket write failed');
      expect(relay.sessionId, isNull);
    });
  });

  group('event guards: wrong topic and null session id are ignored', () {
    GatewayEventFrame liveEvent(
      Map<String, dynamic> data, {
      EventTopic topic = EventTopic.liveSessionFrame,
      String rawTopic = 'live_session.frame',
    }) =>
        GatewayEventFrame(topic: topic, rawTopic: rawTopic, data: data);

    test('wrong-topic event with matching sessionId is dropped', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final frames = <LiveSessionFrame>[];
      final chunks = <LivePcmChunk>[];
      final fsub = relay.frames.listen(frames.add);
      addTearDown(fsub.cancel);
      final csub = relay.pcmChunks.listen(chunks.add);
      addTearDown(csub.cancel);

      client.emit(liveEvent(
        <String, dynamic>{
          'sessionId': 'sess-w223',
          'message': '{"setupComplete":{}}',
        },
        topic: EventTopic.tokenDelta,
        rawTopic: 'token.delta',
      ));
      client.emit(liveEvent(
        <String, dynamic>{
          'sessionId': 'sess-w223',
          'message': '{"setupComplete":{}}',
        },
        topic: EventTopic.unknown,
        rawTopic: 'some.future.topic',
      ));
      await _pump();

      expect(frames, isEmpty);
      expect(chunks, isEmpty);
      expect(relay.state, LiveSessionState.connected);
    });

    test('matching-topic wrong-session and null-id frames are dropped', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final frames = <LiveSessionFrame>[];
      final fsub = relay.frames.listen(frames.add);
      addTearDown(fsub.cancel);

      // Wrong session id.
      client.emit(liveEvent(<String, dynamic>{
        'sessionId': 'someone-else',
        'message': '{"setupComplete":{}}',
      }));
      // Missing sessionId (null on the wire) while we hold a session.
      client.emit(liveEvent(<String, dynamic>{
        'message': '{"setupComplete":{}}',
      }));
      await _pump();

      expect(frames, isEmpty);
      expect(relay.state, LiveSessionState.connected);
      expect(relay.sessionId, 'sess-w223');
    });

    test('frames before any session (null _sessionId) are dropped', () async {
      final client = _GatedFakeClient();
      final relay = LiveSessionRelayClient(client: client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final frames = <LiveSessionFrame>[];
      final fsub = relay.frames.listen(frames.add);
      addTearDown(fsub.cancel);

      // No listener registered yet and no session: emit is a harmless no-op.
      client.emit(liveEvent(<String, dynamic>{
        'sessionId': 'sess-w223',
        'message': '{"setupComplete":{}}',
      }));
      await _pump();
      expect(frames, isEmpty);
      expect(relay.state, LiveSessionState.idle);

      // Now connect for real and prove the same frame shape IS accepted,
      // with seq/ts_ms stamped through.
      expect(await relay.connect(sessionId: 'sess-w223'),
          LiveSessionState.connected);
      client.emit(liveEvent(<String, dynamic>{
        'sessionId': 'sess-w223',
        'message': '{"setupComplete":{}}',
        'seq': 3,
        'ts_ms': 99,
      }));
      await _pump();
      expect(frames, hasLength(1));
      expect(frames.single.sessionId, 'sess-w223');
      expect(frames.single.seq, 3);
      expect(frames.single.tsMs, 99);
    });

    test('stale listener after failure (null _sessionId) drops frames (327)', () async {
      final client = _GatedFakeClient();
      client.replyFor = (action, payload) {
        if (action == 'event.subscribe') return _ok(action);
        if (action == 'live_session.connect') {
          return _err(action, 'boom', code: 'gone');
        }
        return _ok(action);
      };
      final relay = LiveSessionRelayClient(client: client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });

      // Capture the relay's event listener while it is still attached,
      // then let the connect fail: _markUnavailable clears _sessionId
      // and detaches, but an in-flight callback using the stale
      // reference must still be dropped by the _sessionId == null guard.
      final connecting = relay.connect(sessionId: 'sess-w223');
      // Listener registration is synchronous in connect(); capture before
      // the fake RPCs complete and _markUnavailable detaches it.
      expect(client.listeners, hasLength(1));
      final stale = client.listeners.single;

      expect(await connecting, LiveSessionState.unavailable);
      expect(relay.sessionId, isNull);
      expect(client.listeners, isEmpty);

      final frames = <LiveSessionFrame>[];
      final chunks = <LivePcmChunk>[];
      final fsub = relay.frames.listen(frames.add);
      addTearDown(fsub.cancel);
      final csub = relay.pcmChunks.listen(chunks.add);
      addTearDown(csub.cancel);

      stale(liveEvent(<String, dynamic>{
        'sessionId': 'sess-w223',
        'message': '{"setupComplete":{}}',
      }));
      await _pump();

      expect(frames, isEmpty);
      expect(chunks, isEmpty);
      expect(relay.state, LiveSessionState.unavailable);
    });

    test('valid frame after guards still decodes inlineData PCM', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final frames = <LiveSessionFrame>[];
      final chunks = <LivePcmChunk>[];
      final fsub = relay.frames.listen(frames.add);
      addTearDown(fsub.cancel);
      final csub = relay.pcmChunks.listen(chunks.add);
      addTearDown(csub.cancel);

      final pcm = Uint8List.fromList(<int>[9, 8, 7]);
      final message = jsonEncode(<String, dynamic>{
        'serverContent': <String, dynamic>{
          'modelTurn': <String, dynamic>{
            'parts': <dynamic>[
              <String, dynamic>{
                'inlineData': <String, dynamic>{
                  'mimeType': 'audio/pcm;rate=16000',
                  'data': base64Encode(pcm),
                },
              },
            ],
          },
        },
      });
      client.emit(liveEvent(<String, dynamic>{
        'sessionId': 'sess-w223',
        'message': message,
      }));
      await _pump();

      expect(frames, hasLength(1));
      expect(frames.single.message, message);
      expect(chunks, hasLength(1));
      expect(chunks.single.bytes, pcm);
      expect(chunks.single.sampleRate, 16000);
    });
  });

  group('malformed decoded/parts are skipped, valid parts processed', () {
    Future<void> driveAndExpect(
      _GatedFakeClient client,
      LiveSessionRelayClient relay,
      String message, {
      required List<LivePcmChunk> chunks,
    }) async {
      client.emit(GatewayEventFrame(
        topic: EventTopic.liveSessionFrame,
        rawTopic: 'live_session.frame',
        data: <String, dynamic>{
          'sessionId': relay.sessionId,
          'message': message,
        },
      ));
      await _pump();
    }

    test('non-Map decoded JSON (list/number/string) yields no PCM', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final chunks = <LivePcmChunk>[];
      final csub = relay.pcmChunks.listen(chunks.add);
      addTearDown(csub.cancel);

      for (final bad in <String>['42', '"hello"', 'true', '[1,2,3]', 'null']) {
        await driveAndExpect(client, relay, bad, chunks: chunks);
      }
      await _pump();
      expect(chunks, isEmpty);
      expect(relay.state, LiveSessionState.connected);
    });

    test('non-Map serverContent/modelTurn and non-List parts yield no PCM', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final chunks = <LivePcmChunk>[];
      final csub = relay.pcmChunks.listen(chunks.add);
      addTearDown(csub.cancel);

      final validB64 = base64Encode(Uint8List.fromList(<int>[1, 2]));
      final cases = <String>[
        // serverContent is a String, not a Map (355-equivalent guard chain)
        jsonEncode(<String, dynamic>{'serverContent': 'nope'}),
        // serverContent is a List
        jsonEncode(<String, dynamic>{
          'serverContent': <dynamic>[1],
        }),
        // modelTurn is a String
        jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{'modelTurn': 'nope'},
        }),
        // parts is a Map, not a List (361)
        jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{
            'modelTurn': <String, dynamic>{
              'parts': <String, dynamic>{
                'inlineData': <String, dynamic>{
                  'mimeType': 'audio/pcm',
                  'data': validB64,
                },
              },
            },
          },
        }),
        // parts is a String, not a List (361)
        jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{
            'modelTurn': <String, dynamic>{'parts': 'nope'},
          },
        }),
      ];
      for (final message in cases) {
        await driveAndExpect(client, relay, message, chunks: chunks);
      }
      await _pump();
      expect(chunks, isEmpty);
      expect(relay.state, LiveSessionState.connected);
    });

    test('non-Map parts are skipped; later valid part still emits', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final chunks = <LivePcmChunk>[];
      final csub = relay.pcmChunks.listen(chunks.add);
      addTearDown(csub.cancel);

      final good = Uint8List.fromList(<int>[5, 6, 7, 8]);
      final message = jsonEncode(<String, dynamic>{
        'serverContent': <String, dynamic>{
          'modelTurn': <String, dynamic>{
            'parts': <dynamic>[
              'a bare string part',
              42,
              null,
              <dynamic>[1, 2],
              <String, dynamic>{'text': 'no inlineData here'},
              <String, dynamic>{
                'inlineData': <String, dynamic>{
                  'mimeType': 'audio/pcm;rate=22050',
                  'data': base64Encode(good),
                },
              },
            ],
          },
        },
      });
      await driveAndExpect(client, relay, message, chunks: chunks);
      await _pump();

      expect(chunks, hasLength(1));
      expect(chunks.single.bytes, good);
      expect(chunks.single.sampleRate, 22050);
    });

    test('empty data, bad base64, and non-pcm mime skipped; valid emits', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final chunks = <LivePcmChunk>[];
      final csub = relay.pcmChunks.listen(chunks.add);
      addTearDown(csub.cancel);

      final good = Uint8List.fromList(<int>[255, 0]);
      final message = jsonEncode(<String, dynamic>{
        'serverContent': <String, dynamic>{
          'modelTurn': <String, dynamic>{
            'parts': <dynamic>[
              // empty data string (370: data.isEmpty)
              <String, dynamic>{
                'inlineData': <String, dynamic>{
                  'mimeType': 'audio/pcm',
                  'data': '',
                },
              },
              // non-base64 data -> catch/continue (375)
              <String, dynamic>{
                'inlineData': <String, dynamic>{
                  'mimeType': 'audio/pcm',
                  'data': '####not-base64####',
                },
              },
              // non-pcm mime -> skipped before decode
              <String, dynamic>{
                'inlineData': <String, dynamic>{
                  'mimeType': 'image/png',
                  'data': base64Encode(good),
                },
              },
              // valid part at the end must still be emitted
              <String, dynamic>{
                'inlineData': <String, dynamic>{
                  'mimeType': 'audio/pcm',
                  'data': base64Encode(good),
                },
              },
            ],
          },
        },
      });
      await driveAndExpect(client, relay, message, chunks: chunks);
      await _pump();

      expect(chunks, hasLength(1));
      expect(chunks.single.bytes, good);
      expect(chunks.single.sampleRate, kGeminiLiveSampleRate);
    });

    test('empty-bytes payload (data decodes to zero bytes) is skipped', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final chunks = <LivePcmChunk>[];
      final csub = relay.pcmChunks.listen(chunks.add);
      addTearDown(csub.cancel);

      // base64Encode of an empty list is '' which is caught by the
      // data.isEmpty guard; the bytes.isEmpty guard (378) is the last
      // line of defence for any non-empty string decoding to zero
      // bytes. Assert the observable contract both ways: empty data
      // and a valid trailing part inside one frame.
      final good = Uint8List.fromList(<int>[3, 4]);
      final message = jsonEncode(<String, dynamic>{
        'serverContent': <String, dynamic>{
          'modelTurn': <String, dynamic>{
            'parts': <dynamic>[
              <String, dynamic>{
                'inlineData': <String, dynamic>{
                  'mimeType': 'audio/pcm',
                  'data': base64Encode(Uint8List(0)),
                },
              },
              <String, dynamic>{
                'inlineData': <String, dynamic>{
                  'mimeType': 'audio/pcm',
                  'data': base64Encode(good),
                },
              },
            ],
          },
        },
      });
      await driveAndExpect(client, relay, message, chunks: chunks);
      await _pump();

      expect(chunks, hasLength(1));
      expect(chunks.single.bytes, good);
      expect(relay.state, LiveSessionState.connected);
    });

    test('invalid JSON text frame emits the frame but no PCM, no throw', () async {
      final client = _GatedFakeClient();
      final relay = await _connectedRelay(client);
      addTearDown(() async {
        await relay.dispose();
        client.dispose();
      });
      final frames = <LiveSessionFrame>[];
      final chunks = <LivePcmChunk>[];
      final fsub = relay.frames.listen(frames.add);
      addTearDown(fsub.cancel);
      final csub = relay.pcmChunks.listen(chunks.add);
      addTearDown(csub.cancel);

      await driveAndExpect(client, relay, 'not json at all {', chunks: chunks);
      await _pump();

      expect(frames, hasLength(1));
      expect(frames.single.message, 'not json at all {');
      expect(chunks, isEmpty);
    });
  });
}
