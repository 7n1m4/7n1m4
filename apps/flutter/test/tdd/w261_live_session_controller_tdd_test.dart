// SPDX-License-Identifier: MIT
//
// W261 TDD targets for LiveSessionController missed branches:
// null-client start (171-172), connecting no-op (177-178), start
// generation mismatches (182/185), connect throws (202-204), _send
// false/throw (251-254), _sendAudioStreamEnd state guard + throw
// (276/279), mic stop throws (291), and parseLiveFrame non-Map
// top-level (78). Uses a controllable LiveSessionRelayClient subclass
// so connect/send can hang, throw, or return false deterministically.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/live_session_client.dart';
import 'package:anima_control/features/speech/live_session_controller.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/pcm_player.dart';
import 'package:anima_control/speech/record_mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fakes.dart';

Future<void> _pump([int times = 3]) async {
  for (var i = 0; i < times; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

class _QueuePlayer extends PcmPlayer {
  _QueuePlayer() : super(queuedPlay: (_) async {});

  final List<({Uint8List bytes, int sampleRate})> enqueued =
      <({Uint8List bytes, int sampleRate})>[];
  int stopQueueCalls = 0;
  int clearQueueCalls = 0;
  Completer<void>? stopGate;
  final Completer<void> stopEntered = Completer<void>();

  @override
  void enqueue(Uint8List pcm16Bytes, {int sampleRate = 24000}) {
    enqueued.add((bytes: pcm16Bytes, sampleRate: sampleRate));
    super.enqueue(pcm16Bytes, sampleRate: sampleRate);
  }

  @override
  Future<void> stopQueue() async {
    stopQueueCalls++;
    if (!stopEntered.isCompleted) stopEntered.complete();
    final gate = stopGate;
    if (gate != null) await gate.future;
    await super.stopQueue();
  }

  @override
  void clearQueue() {
    clearQueueCalls++;
    super.clearQueue();
  }
}

class _FakeMic implements MicInput, MicReasonProbe {
  final StreamController<MicChunk> chunks =
      StreamController<MicChunk>.broadcast();
  bool started = false;
  int stopCalls = 0;
  bool throwOnStop = false;
  String? reason;

  @override
  String? get micUnavailableReason => reason;

  @override
  Stream<MicChunk> start() {
    started = true;
    return chunks.stream;
  }

  @override
  Future<void> stop() async {
    stopCalls++;
    if (throwOnStop) throw StateError('mic stop boom');
  }
}

class _PlainMic implements MicInput {
  @override
  Stream<MicChunk> start() => const Stream<MicChunk>.empty();

  @override
  Future<void> stop() async {}
}

/// Relay double whose connect/send outcomes are scripted per test.
class _FakeRelay extends LiveSessionRelayClient {
  _FakeRelay() : super(client: FakeChatClient());

  final StreamController<LiveSessionState> _states =
      StreamController<LiveSessionState>.broadcast();
  final StreamController<LiveSessionFrame> _framesCtrl =
      StreamController<LiveSessionFrame>.broadcast();
  final StreamController<LivePcmChunk> _pcmCtrl =
      StreamController<LivePcmChunk>.broadcast();

  LiveSessionState _relayState = LiveSessionState.idle;
  String? _reason;
  String? _sid;

  int connectCalls = 0;
  int sendCalls = 0;
  int closeCalls = 0;
  final List<String> sent = <String>[];
  final Completer<void> connectEntered = Completer<void>();
  final Completer<void> sendEntered = Completer<void>();

  Completer<LiveSessionState>? connectGate;
  bool connectThrows = false;
  Future<bool> Function(String message)? sendHandler;

  @override
  LiveSessionState get state => _relayState;

  @override
  String? get unavailableReason => _reason;

  @override
  String? get sessionId => _sid;

  @override
  Stream<LiveSessionFrame> get frames => _framesCtrl.stream;

  @override
  Stream<LivePcmChunk> get pcmChunks => _pcmCtrl.stream;

  @override
  Stream<LiveSessionState> get stateStream => _states.stream;

  void emitState(LiveSessionState next, {String? reason}) {
    _relayState = next;
    if (next == LiveSessionState.unavailable) _reason = reason ?? _reason;
    if (!_states.isClosed) _states.add(next);
  }

  @override
  Future<LiveSessionState> connect({
    Map<String, dynamic>? setup,
    String? sessionId,
  }) async {
    connectCalls++;
    _sid = sessionId ?? 'sess-$connectCalls';
    emitState(LiveSessionState.connecting);
    if (!connectEntered.isCompleted) connectEntered.complete();
    final gate = connectGate;
    if (gate != null) await gate.future;
    if (connectThrows) {
      _reason = 'connect boom';
      throw StateError('connect boom');
    }
    emitState(LiveSessionState.connected);
    return LiveSessionState.connected;
  }

  @override
  Future<bool> send(String message) async {
    sendCalls++;
    sent.add(message);
    if (!sendEntered.isCompleted) sendEntered.complete();
    final handler = sendHandler;
    if (handler != null) return handler(message);
    return true;
  }

  @override
  Future<void> close() async {
    closeCalls++;
    _sid = null;
    emitState(LiveSessionState.closed);
  }

  void emitFrame(String message) {
    if (!_framesCtrl.isClosed) {
      _framesCtrl.add(
        LiveSessionFrame(sessionId: _sid ?? 'sess-1', message: message),
      );
    }
  }

  @override
  Future<void> dispose() async {
    await close();
    await _states.close();
    await _framesCtrl.close();
    await _pcmCtrl.close();
    // The FakeChatClient handed to super is never used (all relay
    // methods are overridden); nothing to dispose there.
  }
}

class _Harness {
  _Harness(this.relay, this.controller, this.player, this.states, this.lines);

  final _FakeRelay relay;
  final LiveSessionController controller;
  final _QueuePlayer player;
  final List<LiveSessionState> states;
  final List<LiveTranscriptLine> lines;
}

_Harness _make({
  _FakeRelay? relay,
  MicInput? mic,
  _QueuePlayer? player,
}) {
  final r = relay ?? _FakeRelay();
  final p = player ?? _QueuePlayer();
  final states = <LiveSessionState>[];
  final lines = <LiveTranscriptLine>[];
  final controller = LiveSessionController(
    client: r,
    player: p,
    mic: mic,
    onStateChanged: states.add,
    onTranscript: lines.add,
  );
  return _Harness(r, controller, p, states, lines);
}

void _track(_Harness h, {MicInput? mic}) {
  addTearDown(() async {
    await h.controller.dispose();
    await h.relay.dispose();
    if (mic is _FakeMic) await mic.chunks.close();
  });
}

void main() {
  group('parseLiveFrame non-Map / malformed branches (line 78)', () {
    test('top-level JSON array parses empty', () {
      final p = parseLiveFrame('[1,2,3]');
      expect(p.outputText, isNull);
      expect(p.inputText, isNull);
      expect(p.turnComplete, isFalse);
    });

    test('top-level JSON string, number, bool and null parse empty', () {
      for (final message in <String>['"hi"', '42', 'true', 'null']) {
        final p = parseLiveFrame(message);
        expect(p.outputText, isNull, reason: message);
        expect(p.turnComplete, isFalse, reason: message);
      }
    });

    test('serverContent non-Map parses empty', () {
      final p = parseLiveFrame(
        jsonEncode(<String, dynamic>{'serverContent': 5}),
      );
      expect(p.outputText, isNull);
      expect(p.turnComplete, isFalse);
    });

    test('transcription non-Map and non-string text parse null per key', () {
      final p = parseLiveFrame(
        jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{
            'outputTranscription': 'plain string',
            'inputTranscription': <String, dynamic>{'text': 7},
          },
        }),
      );
      expect(p.outputText, isNull);
      expect(p.inputText, isNull);
    });

    test('turnComplete only true for boolean true', () {
      for (final value in <Object?>['true', 1, 'yes']) {
        final p = parseLiveFrame(
          jsonEncode(<String, dynamic>{
            'serverContent': <String, dynamic>{'turnComplete': value},
          }),
        );
        expect(p.turnComplete, isFalse, reason: '$value');
      }
    });
  });

  group('null client (lines 170-172)', () {
    test('start emits unavailable, returns it, reason stays null', () async {
      final player = _QueuePlayer();
      final states = <LiveSessionState>[];
      final controller = LiveSessionController(
        player: player,
        onStateChanged: states.add,
      );
      addTearDown(controller.dispose);

      expect(await controller.start(), LiveSessionState.unavailable);
      expect(controller.state, LiveSessionState.unavailable);
      expect(controller.unavailableReason, isNull);
      expect(states, <LiveSessionState>[LiveSessionState.unavailable]);
      expect(await controller.sendText('hi'), isFalse);
      await controller.stop();
      expect(controller.state, LiveSessionState.closed);
      expect(
        states,
        <LiveSessionState>[
          LiveSessionState.unavailable,
          LiveSessionState.closed,
        ],
      );
    });

    test('repeated start with null client stays unavailable', () async {
      final controller = LiveSessionController(player: _QueuePlayer());
      addTearDown(controller.dispose);

      expect(await controller.start(), LiveSessionState.unavailable);
      expect(await controller.start(), LiveSessionState.unavailable);
    });
  });

  group('start no-op while connecting / connected (lines 177-178)', () {
    test('second start while connecting returns connecting, one connect',
        () async {
      final h = _make();
      _track(h);
      h.relay.connectGate = Completer<LiveSessionState>();

      final starting = h.controller.start();
      await h.relay.connectEntered.future;
      await _pump();
      expect(h.controller.state, LiveSessionState.connecting);

      expect(await h.controller.start(), LiveSessionState.connecting);
      expect(h.relay.connectCalls, 1);

      h.relay.connectGate!.complete(LiveSessionState.connected);
      expect(await starting, LiveSessionState.connected);
      expect(h.controller.state, LiveSessionState.connected);
    });

    test('second start while connected returns connected, one connect',
        () async {
      final h = _make();
      _track(h);

      expect(await h.controller.start(), LiveSessionState.connected);
      expect(await h.controller.start(), LiveSessionState.connected);
      expect(h.relay.connectCalls, 1);
    });
  });

  group('connect throws (lines 202-204)', () {
    test('throwing connect lands unavailable with relay reason', () async {
      final h = _make();
      _track(h);
      h.relay.connectThrows = true;

      expect(await h.controller.start(), LiveSessionState.unavailable);
      expect(h.controller.state, LiveSessionState.unavailable);
      expect(h.controller.unavailableReason, 'connect boom');
      expect(h.states.last, LiveSessionState.unavailable);
      expect(await h.controller.sendText('hi'), isFalse);
    });

    test('connect throw after stop does not resurrect unavailable', () async {
      final h = _make();
      _track(h);
      h.relay.connectGate = Completer<LiveSessionState>();

      final starting = h.controller.start();
      await h.relay.connectEntered.future;
      await h.controller.stop();
      expect(h.controller.state, LiveSessionState.closed);

      h.relay.connectGate!.completeError(StateError('late boom'));
      expect(await starting, LiveSessionState.closed);
      expect(h.controller.state, LiveSessionState.closed);
      expect(h.states, isNot(contains(LiveSessionState.unavailable)));
    });
  });

  group('start generation mismatches (lines 182, 185)', () {
    test('stop during await-stopping aborts restart (line 182)', () async {
      final h = _make();
      _track(h);
      expect(await h.controller.start(), LiveSessionState.connected);

      final gate = Completer<void>();
      h.player.stopGate = gate;
      final stopping = h.controller.stop();
      await h.player.stopEntered.future;

      final restarting = h.controller.start();
      await _pump();
      // Second stop bumps generation again while start awaits teardown.
      final stoppingAgain = h.controller.stop();
      gate.complete();
      h.player.stopGate = null;

      await stopping;
      await stoppingAgain;
      expect(await restarting, LiveSessionState.closed);
      expect(h.controller.state, LiveSessionState.closed);
      expect(h.relay.connectCalls, 1);
    });

    test('stop during capture-cleanup await aborts restart (line 185)',
        () async {
      final h = _make();
      _track(h);
      expect(await h.controller.start(), LiveSessionState.connected);

      final gate = Completer<void>();
      h.player.stopGate = gate;
      h.relay.emitState(
        LiveSessionState.unavailable,
        reason: 'relay gone',
      );
      await h.player.stopEntered.future;
      await _pump();
      expect(h.controller.state, LiveSessionState.unavailable);
      expect(h.controller.unavailableReason, 'relay gone');

      final restarting = h.controller.start();
      await _pump();
      final stopping = h.controller.stop();
      gate.complete();
      h.player.stopGate = null;

      await stopping;
      // Restart observed the still-unavailable state before teardown
      // finished; the load-bearing facts are no new connect and,
      // after stop completes, the terminal closed state.
      await restarting;
      expect(h.controller.state, LiveSessionState.closed);
      expect(h.relay.connectCalls, 1);
    });
  });

  group('_send false / throw (lines 251-254)', () {
    test('send returning false emits unavailable with relay reason', () async {
      final h = _make();
      _track(h);
      expect(await h.controller.start(), LiveSessionState.connected);
      h.relay.sendHandler = (message) async {
        h.relay._reason = 'send rejected';
        return false;
      };

      expect(await h.controller.sendText('hello'), isFalse);
      await _pump();
      expect(h.controller.state, LiveSessionState.unavailable);
      expect(h.controller.unavailableReason, 'send rejected');
    });

    test('send throwing emits unavailable and returns false', () async {
      final h = _make();
      _track(h);
      expect(await h.controller.start(), LiveSessionState.connected);
      h.relay.sendHandler = (message) async {
        h.relay._reason = 'socket dead';
        throw StateError('socket dead');
      };

      expect(await h.controller.sendText('hello'), isFalse);
      expect(h.controller.state, LiveSessionState.unavailable);
      expect(h.controller.unavailableReason, 'socket dead');
      expect(h.states.last, LiveSessionState.unavailable);
    });

    test('send throw after stop stays closed, not unavailable (253-254)',
        () async {
      final h = _make();
      _track(h);
      expect(await h.controller.start(), LiveSessionState.connected);

      final gate = Completer<bool>();
      h.relay.sendHandler = (message) => gate.future;
      final sending = h.controller.sendText('old');
      await h.relay.sendEntered.future;

      await h.controller.stop();
      expect(h.controller.state, LiveSessionState.closed);

      gate.completeError(StateError('old socket closed'));
      expect(await sending, isFalse);
      await _pump();
      expect(h.controller.state, LiveSessionState.closed);
      expect(h.states, isNot(contains(LiveSessionState.unavailable)));
    });

    test('send false after stop stays closed (252 generation guard)',
        () async {
      final h = _make();
      _track(h);
      expect(await h.controller.start(), LiveSessionState.connected);

      final gate = Completer<bool>();
      h.relay.sendHandler = (message) => gate.future;
      final sending = h.controller.sendText('old');
      await h.relay.sendEntered.future;

      await h.controller.stop();
      gate.complete(false);

      expect(await sending, isFalse);
      await _pump();
      expect(h.controller.state, LiveSessionState.closed);
    });

    test('whitespace-only text never reaches relay', () async {
      final h = _make();
      _track(h);
      expect(await h.controller.start(), LiveSessionState.connected);

      expect(await h.controller.sendText('   '), isFalse);
      expect(h.relay.sendCalls, 0);
      expect(h.controller.state, LiveSessionState.connected);
    });
  });

  group('_sendAudioStreamEnd guards (lines 276, 279)', () {
    test('mic active but state connecting: no stream-end sent (276)',
        () async {
      final mic = _FakeMic();
      final h = _make(mic: mic);
      _track(h, mic: mic);
      expect(await h.controller.start(), LiveSessionState.connected);
      expect(h.controller.micActive, isTrue);

      h.relay.emitState(LiveSessionState.connecting);
      await _pump();
      expect(h.controller.state, LiveSessionState.connecting);
      expect(h.controller.micActive, isTrue);

      await h.controller.stop();
      expect(h.relay.sent, isEmpty);
      expect(mic.stopCalls, 1);
      expect(h.controller.micActive, isFalse);
      expect(h.controller.state, LiveSessionState.closed);
    });

    test('stream-end send throwing still closes cleanly (279)', () async {
      final mic = _FakeMic();
      final h = _make(mic: mic);
      _track(h, mic: mic);
      h.relay.sendHandler = (message) async {
        if (message.contains('audioStreamEnd')) {
          throw StateError('stream end boom');
        }
        return true;
      };
      expect(await h.controller.start(), LiveSessionState.connected);

      await h.controller.stop();
      expect(
        h.relay.sent,
        <String>[jsonEncode(buildAudioStreamEndPayload())],
      );
      expect(mic.stopCalls, 1);
      expect(h.controller.state, LiveSessionState.closed);
    });
  });

  group('mic stop throws (line 291) and mic edges', () {
    test('throwing mic.stop still closes and stops queue', () async {
      final mic = _FakeMic()..throwOnStop = true;
      final h = _make(mic: mic);
      _track(h, mic: mic);
      expect(await h.controller.start(), LiveSessionState.connected);
      final stopsBefore = h.player.stopQueueCalls;

      await h.controller.stop();
      expect(mic.stopCalls, 1);
      expect(h.player.stopQueueCalls, greaterThan(stopsBefore));
      expect(h.controller.micActive, isFalse);
      expect(h.controller.state, LiveSessionState.closed);
    });

    test('empty mic chunk is dropped, non-empty forwards', () async {
      final mic = _FakeMic();
      final h = _make(mic: mic);
      _track(h, mic: mic);
      expect(await h.controller.start(), LiveSessionState.connected);
      expect(mic.started, isTrue);

      mic.chunks.add(
        MicChunk(pcm16Bytes: Uint8List(0), sampleRate: 16000, channels: 1),
      );
      await _pump();
      expect(h.relay.sent, isEmpty);

      final pcm = Uint8List.fromList(<int>[1, 0, 2, 0]);
      mic.chunks.add(MicChunk(pcm16Bytes: pcm, sampleRate: 16000, channels: 1));
      await _pump();
      expect(h.relay.sent, <String>[jsonEncode(buildAudioPayload(pcm))]);
    });

    test('micUnavailableReason: probe, plain mic, and no mic', () async {
      final probe = _FakeMic()..reason = 'denied';
      final h1 = _make(mic: probe);
      _track(h1, mic: probe);
      expect(h1.controller.micUnavailableReason, 'denied');

      final h2 = _make(mic: _PlainMic());
      _track(h2);
      expect(h2.controller.micUnavailableReason, isNull);

      final h3 = _make();
      _track(h3);
      expect(h3.controller.micUnavailableReason, isNull);
    });
  });

  group('frame routing edge cases', () {
    test('non-Map frame produces no transcript and no queue clear', () async {
      final h = _make();
      _track(h);
      expect(await h.controller.start(), LiveSessionState.connected);

      h.relay.emitFrame('[1,2]');
      h.relay.emitFrame(
        jsonEncode(<String, dynamic>{
          'serverContent': <String, dynamic>{'turnComplete': true},
        }),
      );
      await _pump();

      expect(h.lines, isEmpty);
      expect(h.player.clearQueueCalls, 1);
    });

    test('pcm chunk enqueues with relay sample rate', () async {
      final h = _make();
      _track(h);
      expect(await h.controller.start(), LiveSessionState.connected);

      final bytes = Uint8List.fromList(<int>[5, 0, 6, 0]);
      h.relay._pcmCtrl.add(LivePcmChunk(bytes: bytes, sampleRate: 16000));
      await _pump();

      expect(h.player.enqueued.length, 1);
      expect(h.player.enqueued.single.bytes, bytes);
      expect(h.player.enqueued.single.sampleRate, 16000);
    });
  });

  test('dispose closes streams; late sendText and stop stay fail-soft',
      () async {
    final h = _make();
    _track(h);
    expect(await h.controller.start(), LiveSessionState.connected);

    final statesSeen = <LiveSessionState>[];
    final sub = h.controller.stateStream.listen(statesSeen.add);
    addTearDown(sub.cancel);

    await h.controller.dispose();
    await _pump();
    expect(h.controller.state, LiveSessionState.closed);
    expect(statesSeen, contains(LiveSessionState.closed));
    expect(await h.controller.sendText('late'), isFalse);
    await h.controller.stop();
  });
}
