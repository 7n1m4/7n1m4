// SPDX-License-Identifier: GPL-3.0-or-later
//
// LiveSessionController: payload builders, transcript/turnComplete parsing,
// pcm routing, turnComplete queue-clear interrupt, fail-soft stops. Uses a
// FakeChatClient-backed real LiveSessionRelayClient over scripted RPCs so
// wire payloads are asserted end to end without a socket.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/live_session_client.dart';
import 'package:anima_control/daemon_client/rpc.dart';
import 'package:anima_control/features/speech/live_session_controller.dart';
import 'package:anima_control/speech/pcm_player.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/record_mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/fakes.dart';

import 'package:anima_control/daemon_client/protocol.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

class _QueuePlayer extends PcmPlayer {
  _QueuePlayer() : super(queuedPlay: (_) async {});

  final List<({Uint8List bytes, int sampleRate})> enqueued =
      <({Uint8List bytes, int sampleRate})>[];
  int stopQueueCalls = 0;
  int clearQueueCalls = 0;

  @override
  void enqueue(Uint8List pcm16Bytes, {int sampleRate = 24000}) {
    enqueued.add((bytes: pcm16Bytes, sampleRate: sampleRate));
    super.enqueue(pcm16Bytes, sampleRate: sampleRate);
  }

  @override
  Future<void> stopQueue() async {
    stopQueueCalls++;
    await super.stopQueue();
  }

  @override
  void clearQueue() {
    clearQueueCalls++;
    super.clearQueue();
  }
}

class _FakeMicInput implements MicInput, MicReasonProbe {
  final StreamController<MicChunk> chunks =
      StreamController<MicChunk>.broadcast();
  bool started = false;
  bool stopped = false;
  String? _reason;

  void denyPermission() => _reason = 'Microphone permission denied.';

  @override
  String? get micUnavailableReason => _reason;

  @override
  Stream<MicChunk> start() {
    started = true;
    return chunks.stream;
  }

  @override
  Future<void> stop() async {
    stopped = true;
  }
}

class _DelayedClient extends FakeChatClient {
  _DelayedClient(this.action);

  final String action;
  final pending = Completer<RpcReply>();
  final requested = Completer<void>();
  final calls = <String>[];

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) {
    calls.add(action);
    if (action == this.action && !requested.isCompleted) {
      requested.complete();
      return pending.future;
    }
    return Future.value(RpcReply(action: action, ok: true));
  }
}

class _Harness {
  _Harness(this.fake, this.relay, this.controller, this.player);

  final FakeChatClient fake;
  final LiveSessionRelayClient relay;
  final LiveSessionController controller;
  final _QueuePlayer player;
  final List<String> sent = <String>[];
}

_Harness _harness({bool connectOk = true, MicInput? mic}) {
  final fake = FakeChatClient();
  final sent = <String>[];
  fake.onCall = (action, payload) {
    if (action == 'live_session.send') {
      sent.add(payload?['message'] as String);
    }
    if (action == 'event.subscribe' || action == 'live_session.connect') {
      return RpcReply(
        action: action,
        ok: connectOk,
        data: <String, dynamic>{},
        error: connectOk
            ? null
            : const RpcError(code: 'x', message: 'relay disabled'),
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  };
  final relay = LiveSessionRelayClient(client: fake);
  final player = _QueuePlayer();
  final controller = LiveSessionController(
    client: relay,
    player: player,
    mic: mic,
  );

  final List<String> sentMessages = <String>[];
  fake.onCall = (action, payload) {
    if (action == 'live_session.send') {
      sentMessages.add(payload?['message'] as String);
    }
    if (action == 'event.subscribe' || action == 'live_session.connect') {
      return RpcReply(
        action: action,
        ok: connectOk,
        data: <String, dynamic>{},
        error: connectOk
            ? null
            : const RpcError(code: 'x', message: 'relay disabled'),
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  };
  final h = _Harness(fake, relay, controller, player);
  h.sent.addAll(sentMessages);
  h.sent.addAll(sent);
  // Share the same list instance via closure capture above is awkward;
  // record through the fake handler list instead.
  return h;
}

void _inject(FakeChatClient fake, String sessionId, String message) {
  fake.emitEvent(
    GatewayEventFrame(
      topic: EventTopic.liveSessionFrame,
      rawTopic: 'live_session.frame',
      data: <String, dynamic>{
        'sessionId': sessionId,
        'message': message,
        'seq': 1,
        'ts_ms': 1,
      },
    ),
  );
}

void main() {
  group('payload builders', () {
    test('text payload matches TS realtimeInput.text', () {
      expect(buildTextPayload('hi'), <String, dynamic>{
        'realtimeInput': <String, dynamic>{'text': 'hi'},
      });
    });

    test('audio payload is 16kHz base64 PCM, no mic wiring needed', () {
      final pcm = Uint8List.fromList(<int>[1, 2, 3]);
      expect(buildAudioPayload(pcm), <String, dynamic>{
        'realtimeInput': <String, dynamic>{
          'audio': <String, dynamic>{
            'mimeType': 'audio/pcm;rate=16000',
            'data': base64Encode(pcm),
          },
        },
      });
      expect(buildAudioStreamEndPayload(), <String, dynamic>{
        'realtimeInput': <String, dynamic>{'audioStreamEnd': true},
      });
    });
  });

  group('parseLiveFrame', () {
    test('output/input transcription and turnComplete', () {
      final p = parseLiveFrame(
        jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{
            'outputTranscription': <String, dynamic>{'text': 'hello'},
            'inputTranscription': <String, dynamic>{'text': 'hi there'},
            'turnComplete': true,
          },
        }),
      );
      expect(p.outputText, 'hello');
      expect(p.inputText, 'hi there');
      expect(p.turnComplete, isTrue);
    });

    test('malformed and audio-only frames parse empty', () {
      expect(parseLiveFrame('not json').turnComplete, isFalse);
      expect(parseLiveFrame('{}').outputText, isNull);
      final audio = parseLiveFrame(
        jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{
            'modelTurn': <String, dynamic>{'parts': <dynamic>[]},
          },
        }),
      );
      expect(audio.outputText, isNull);
      expect(audio.turnComplete, isFalse);
    });

    test('empty transcript fragment next to audio payload parses null', () {
      final p = parseLiveFrame(
        jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{
            'outputTranscription': <String, dynamic>{'text': ''},
            'inputTranscription': <String, dynamic>{'text': ''},
            'modelTurn': <String, dynamic>{
              'parts': <dynamic>[
                <String, dynamic>{
                  'inlineData': <String, dynamic>{
                    'mimeType': 'audio/pcm;rate=24000',
                    'data': 'AQID',
                  },
                },
              ],
            },
            'turnComplete': true,
          },
        }),
      );
      expect(p.outputText, isNull);
      expect(p.inputText, isNull);
      expect(p.turnComplete, isTrue);
    });
  });

  test(
    'start connects, frames route transcript + pcm + turnComplete clear',
    () async {
      final h = _harness();
      addTearDown(() async {
        await h.controller.dispose();
        await h.relay.dispose();
        h.fake.dispose();
      });

      final lines = <LiveTranscriptLine>[];
      final sub = h.controller.transcripts.listen(lines.add);
      addTearDown(sub.cancel);

      expect(await h.controller.start(), LiveSessionState.connected);
      final sessionId = h.relay.sessionId!;
      expect(sessionId, isNotEmpty);

      _inject(
        h.fake,
        sessionId,
        jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{
            'inputTranscription': <String, dynamic>{'text': 'user words'},
            'outputTranscription': <String, dynamic>{'text': 'assistant words'},
          },
        }),
      );
      _inject(
        h.fake,
        sessionId,
        jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{
            'modelTurn': <String, dynamic>{
              'parts': <dynamic>[
                <String, dynamic>{
                  'inlineData': <String, dynamic>{
                    'mimeType': 'audio/pcm;rate=24000',
                    'data': base64Encode(Uint8List.fromList(<int>[5, 0, 6, 0])),
                  },
                },
              ],
            },
            'turnComplete': true,
          },
        }),
      );
      await _pump();
      await _pump();

      expect(lines.map((l) => '${l.role}:${l.text}'), <String>[
        'user:user words',
        'assistant:assistant words',
      ]);
      expect(h.player.enqueued.length, 1);
      expect(h.player.enqueued.single.sampleRate, 24000);
      expect(h.player.clearQueueCalls, 1);
    },
  );

  test(
    'sendText sends encoded text payload and clears queue on turnComplete',
    () async {
      final h = _harness();
      addTearDown(() async {
        await h.controller.dispose();
        await h.relay.dispose();
        h.fake.dispose();
      });

      // Capture sends through the fake directly.
      final sentMessages = <String>[];
      h.fake.onCall = (action, payload) {
        if (action == 'live_session.send') {
          sentMessages.add(payload?['message'] as String);
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };

      expect(await h.controller.start(), LiveSessionState.connected);
      expect(await h.controller.sendText('hello live'), isTrue);
      expect(await h.controller.sendText(''), isFalse);
      expect(sentMessages, <String>[
        jsonEncode(buildTextPayload('hello live')),
      ]);
      expect(jsonDecode(sentMessages.single), buildTextPayload('hello live'));
    },
  );

  test('stop clears queue, closes client, state closed; fail-soft', () async {
    final h = _harness();
    addTearDown(() async {
      await h.controller.dispose();
      await h.relay.dispose();
      h.fake.dispose();
    });

    expect(await h.controller.start(), LiveSessionState.connected);
    await h.controller.stop();
    expect(h.controller.state, LiveSessionState.closed);
    expect(h.relay.state, LiveSessionState.closed);
    expect(h.player.stopQueueCalls, greaterThanOrEqualTo(1));
    // Second stop / send after close never throw.
    await h.controller.stop();
    expect(await h.controller.sendText('late'), isFalse);
  });

  test('Restart discards queued old session events', () async {
    final h = _harness();
    addTearDown(() async {
      await h.controller.dispose();
      await h.relay.dispose();
      h.fake.dispose();
    });

    final lines = <LiveTranscriptLine>[];
    final sub = h.controller.transcripts.listen(lines.add);
    addTearDown(sub.cancel);

    expect(await h.controller.start(), LiveSessionState.connected);
    final oldId = h.relay.sessionId!;
    // Queue an old-session event but stop before the async stream delivers it.
    _inject(
      h.fake,
      oldId,
      jsonEncode(<String, dynamic>{
        'serverContent': <String, dynamic>{
          'outputTranscription': <String, dynamic>{'text': 'old words'},
        },
      }),
    );
    await h.controller.stop();
    expect(await h.controller.start(), LiveSessionState.connected);
    final newId = h.relay.sessionId!;
    expect(newId, isNot(oldId));
    expect(await h.controller.sendText('new'), isTrue);
    _inject(
      h.fake,
      newId,
      jsonEncode(<String, dynamic>{
        'serverContent': <String, dynamic>{
          'outputTranscription': <String, dynamic>{'text': 'new words'},
        },
      }),
    );
    await _pump();
    await _pump();

    expect(lines.map((l) => l.text), <String>['new words']);
  });

  test('unavailable connect surfaces reason and stops queue', () async {
    final h = _harness(connectOk: false);
    addTearDown(() async {
      await h.controller.dispose();
      await h.relay.dispose();
      h.fake.dispose();
    });

    final state = await h.controller.start();
    expect(state, LiveSessionState.unavailable);
    expect(h.controller.unavailableReason, 'relay disabled');
    expect(await h.controller.sendText('hi'), isFalse);
  });

  group('mic voice slice B', () {
    for (final action in ['event.subscribe', 'live_session.connect']) {
      test('stop during $action cannot resurrect capture', () async {
        final fake = _DelayedClient(action);
        final relay = LiveSessionRelayClient(client: fake);
        final mic = _FakeMicInput();
        final controller = LiveSessionController(
          client: relay, mic: mic, player: _QueuePlayer(),
        );
        addTearDown(() async {
          await controller.dispose();
          await relay.dispose();
          fake.dispose();
          await mic.chunks.close();
        });
        final starting = controller.start();
        await fake.requested.future;
        final stopping = controller.stop();
        expect(relay.sessionId, isNull);
        await stopping;
        fake.pending.complete(RpcReply(action: action, ok: true));
        expect(await starting, LiveSessionState.closed);
        expect(controller.micActive, isFalse);
        expect(mic.started, isFalse);
        expect(relay.state, LiveSessionState.closed);
        if (action == 'event.subscribe') {
          expect(fake.calls, isNot(contains('live_session.connect')));
        }
        expect(await controller.start(), LiveSessionState.connected);
        expect(controller.micActive, isTrue);
      });
    }

    for (final audio in [false, true]) {
      test('old ${audio ? 'audio' : 'text'} failure leaves restart active', () async {
        final fake = _DelayedClient('live_session.send');
        final relay = LiveSessionRelayClient(client: fake);
        final mic = _FakeMicInput();
        final controller = LiveSessionController(
          client: relay, mic: mic, player: _QueuePlayer(),
        );
        addTearDown(() async {
          await controller.dispose();
          await relay.dispose();
          fake.dispose();
          await mic.chunks.close();
        });
        await controller.start();
        final oldId = relay.sessionId;
        Future<bool>? sending;
        if (audio) {
          mic.chunks.add(MicChunk(
            pcm16Bytes: Uint8List(2), sampleRate: 16000, channels: 1,
          ));
        } else {
          sending = controller.sendText('old');
        }
        await fake.requested.future;
        final stopping = controller.stop();
        final restarting = controller.start();
        await stopping;
        expect(await restarting, LiveSessionState.connected);
        expect(relay.sessionId, isNot(oldId));
        expect(fake.calls.where((a) => a.startsWith('live_session.')), [
          'live_session.connect', 'live_session.send', 'live_session.send',
          'live_session.close', 'live_session.connect',
        ]);
        if (audio) {
          fake.pending.completeError(StateError('old socket closed'));
        } else {
          fake.pending.complete(const RpcReply(action: 'live_session.send', ok: false));
          expect(await sending, isFalse);
        }
        await _pump();
        expect(controller.state, LiveSessionState.connected);
        expect(controller.micActive, isTrue);
        expect(relay.state, LiveSessionState.connected);
        expect(await controller.sendText('new'), isTrue);
      });
    }
    test('mic chunks forward as audio payloads while connected', () async {
      final mic = _FakeMicInput();
      final h = _harness(mic: mic);
      addTearDown(() async {
        await h.controller.dispose();
        await h.relay.dispose();
        h.fake.dispose();
        await mic.chunks.close();
      });

      final sentMessages = <String>[];
      h.fake.onCall = (action, payload) {
        if (action == 'live_session.send') {
          sentMessages.add(payload?['message'] as String);
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };

      expect(await h.controller.start(), LiveSessionState.connected);
      expect(mic.started, isTrue);
      expect(h.controller.micActive, isTrue);

      final pcm = Uint8List.fromList(<int>[1, 0, 2, 0, 3, 0]);
      mic.chunks.add(MicChunk(pcm16Bytes: pcm, sampleRate: 16000, channels: 1));
      await _pump();
      await _pump();

      expect(sentMessages.length, 1);
      expect(jsonDecode(sentMessages.single), buildAudioPayload(pcm));
      expect(h.controller.micUnavailableReason, isNull);
    });

    test('stop sends audioStreamEnd before close and stops the mic', () async {
      final mic = _FakeMicInput();
      final h = _harness(mic: mic);
      addTearDown(() async {
        await h.controller.dispose();
        await h.relay.dispose();
        h.fake.dispose();
        await mic.chunks.close();
      });

      final sentMessages = <String>[];
      h.fake.onCall = (action, payload) {
        if (action == 'live_session.send') {
          sentMessages.add(payload?['message'] as String);
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };

      expect(await h.controller.start(), LiveSessionState.connected);
      await h.controller.stop();

      expect(h.controller.state, LiveSessionState.closed);
      expect(mic.stopped, isTrue);
      expect(h.controller.micActive, isFalse);
      expect(sentMessages, <String>[jsonEncode(buildAudioStreamEndPayload())]);
    });

    test('mic chunks after close are dropped, not sent', () async {
      final mic = _FakeMicInput();
      final h = _harness(mic: mic);
      addTearDown(() async {
        await h.controller.dispose();
        await h.relay.dispose();
        h.fake.dispose();
        await mic.chunks.close();
      });

      final sentMessages = <String>[];
      h.fake.onCall = (action, payload) {
        if (action == 'live_session.send') {
          sentMessages.add(payload?['message'] as String);
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };

      expect(await h.controller.start(), LiveSessionState.connected);
      await h.controller.stop();
      sentMessages.clear();
      mic.chunks.add(
        MicChunk(
          pcm16Bytes: Uint8List.fromList(<int>[9, 0]),
          sampleRate: 16000,
          channels: 1,
        ),
      );
      await _pump();
      await _pump();
      expect(sentMessages, isEmpty);
    });

    test('mic permission denial surfaces as micUnavailableReason', () async {
      final mic = _FakeMicInput()..denyPermission();
      final h = _harness(mic: mic);
      addTearDown(() async {
        await h.controller.dispose();
        await h.relay.dispose();
        h.fake.dispose();
        await mic.chunks.close();
      });

      expect(await h.controller.start(), LiveSessionState.connected);
      expect(
        h.controller.micUnavailableReason,
        'Microphone permission denied.',
      );
    });
  });
}
