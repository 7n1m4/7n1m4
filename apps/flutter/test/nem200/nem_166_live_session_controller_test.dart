// SPDX-License-Identifier: MIT
//
// Deterministic edge-case coverage for features/speech/live_session_controller.dart:
// connect/disconnect/send guards, unavailable state, transcript/audio events,
// and dispose. No socket, no daemon, no wall-clock waits; the relay and mic are
// scripted doubles and the player records enqueue/stop/clear calls.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/live_session_client.dart';
import 'package:anima_control/features/speech/live_session_controller.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/pcm_player.dart';
import 'package:anima_control/speech/record_mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

class _NullDaemonClient extends DaemonClient {
  _NullDaemonClient()
      : super(transportFactory: () => throw StateError('no transport'));
}

/// Scripted [LiveSessionRelayClient] whose connect/send/close are fully
/// controlled by the test; never touches a socket.
class _FakeRelay extends LiveSessionRelayClient {
  _FakeRelay() : super(client: _NullDaemonClient());

  final StreamController<LiveSessionState> _states =
      StreamController<LiveSessionState>.broadcast();
  final StreamController<LiveSessionFrame> _frames =
      StreamController<LiveSessionFrame>.broadcast();
  final StreamController<LivePcmChunk> _pcm =
      StreamController<LivePcmChunk>.broadcast();

  LiveSessionState _state = LiveSessionState.idle;
  String? _reason;
  String? _sessionId;

  int connectCalls = 0;
  int sendCalls = 0;
  int closeCalls = 0;
  final List<String> sent = <String>[];

  Completer<void> connectEntered = Completer<void>();
  Completer<LiveSessionState>? connectGate;
  bool connectThrows = false;
  Completer<void> sendEntered = Completer<void>();
  Completer<bool>? sendGate;
  Future<bool> Function(String)? sendHandler;

  @override
  LiveSessionState get state => _state;

  @override
  String? get unavailableReason => _reason;

  @override
  String? get sessionId => _sessionId;

  @override
  Stream<LiveSessionState> get stateStream => _states.stream;

  @override
  Stream<LiveSessionFrame> get frames => _frames.stream;

  @override
  Stream<LivePcmChunk> get pcmChunks => _pcm.stream;

  void emitState(LiveSessionState next, {String? reason}) {
    _state = next;
    if (next == LiveSessionState.unavailable) {
      _reason = reason ?? _reason;
    }
    if (!_states.isClosed) _states.add(next);
  }

  void emitFrame(String message) {
    if (!_frames.isClosed) {
      _frames.add(
        LiveSessionFrame(sessionId: _sessionId ?? 'sess-1', message: message),
      );
    }
  }

  @override
  Future<LiveSessionState> connect({
    Map<String, dynamic>? setup,
    String? sessionId,
  }) async {
    connectCalls++;
    _sessionId = sessionId ?? 'sess-$connectCalls';
    emitState(LiveSessionState.connecting);
    final entered = connectEntered;
    if (!entered.isCompleted) entered.complete();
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
    final entered = sendEntered;
    if (!entered.isCompleted) entered.complete();
    final gate = sendGate;
    if (gate != null) return gate.future;
    final handler = sendHandler;
    return handler != null ? handler(message) : true;
  }

  @override
  Future<void> close() async {
    closeCalls++;
    _sessionId = null;
    emitState(LiveSessionState.closed);
  }

  @override
  Future<void> dispose() async {
    await close();
    await _states.close();
    await _frames.close();
    await _pcm.close();
  }
}

class _FakeMic implements MicInput, MicReasonProbe {
  final StreamController<MicChunk> chunks =
      StreamController<MicChunk>.broadcast();
  bool started = false;
  int stopCalls = 0;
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
  }
}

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

void _track(_Harness h) {
  addTearDown(() async {
    await h.controller.dispose();
    await h.relay.dispose();
  });
}

void main() {
  group('connect guards', () {
    test('null client: start emits unavailable with null reason; sendText false',
        () async {
      final player = _QueuePlayer();
      final states = <LiveSessionState>[];
      final controller = LiveSessionController(
        client: null,
        player: player,
        onStateChanged: states.add,
      );
      addTearDown(() async {
        await controller.dispose();
      });

      expect(await controller.start(), LiveSessionState.unavailable);
      expect(controller.state, LiveSessionState.unavailable);
      expect(controller.unavailableReason, isNull);
      expect(states, <LiveSessionState>[LiveSessionState.unavailable]);
      expect(await controller.sendText('hi'), isFalse);
      expect(controller.state, LiveSessionState.unavailable);
    });

    test('start while connected is a no-op: one connect', () async {
      final h = _make();
      _track(h);

      expect(await h.controller.start(), LiveSessionState.connected);
      expect(h.controller.state, LiveSessionState.connected);
      expect(h.relay.connectCalls, 1);

      expect(await h.controller.start(), LiveSessionState.connected);
      expect(h.relay.connectCalls, 1);
      expect(h.controller.state, LiveSessionState.connected);
    });

    test('start while connecting returns connecting: one connect', () async {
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
      expect(h.relay.connectCalls, 1);
    });

    test('connect throws: unavailable with relay reason', () async {
      final h = _make();
      _track(h);
      h.relay.connectThrows = true;

      expect(await h.controller.start(), LiveSessionState.unavailable);
      expect(h.controller.state, LiveSessionState.unavailable);
      expect(h.controller.unavailableReason, 'connect boom');
      expect(h.states.last, LiveSessionState.unavailable);
      expect(await h.controller.sendText('hi'), isFalse);
    });
  });

  group('send guards', () {
    test('sendText blank: false, no relay send, state unchanged', () async {
      final h = _make();
      _track(h);
      await h.controller.start();
      expect(h.controller.state, LiveSessionState.connected);

      expect(await h.controller.sendText('   '), isFalse);
      expect(await h.controller.sendText(''), isFalse);
      expect(h.relay.sendCalls, 0);
      expect(h.controller.state, LiveSessionState.connected);
    });

    test('sendText not connected: false, no relay send', () async {
      final h = _make();
      _track(h);

      expect(await h.controller.sendText('hi'), isFalse);
      expect(h.relay.sendCalls, 0);
      expect(h.controller.state, LiveSessionState.idle);
    });

    test('sendText after stop stays closed even when send throws', () async {
      final h = _make();
      _track(h);
      await h.controller.start();
      expect(h.controller.state, LiveSessionState.connected);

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
  });

  group('unavailable state and mic reason', () {
    test('micUnavailableReason: probe reports reason; plain mic and none null',
        () async {
      final probe = _FakeMic()..reason = 'denied';
      final h1 = _make(mic: probe);
      _track(h1);
      expect(h1.controller.micUnavailableReason, 'denied');

      final h2 = _make(mic: _PlainMic());
      _track(h2);
      expect(h2.controller.micUnavailableReason, isNull);

      final h3 = _make();
      _track(h3);
      expect(h3.controller.micUnavailableReason, isNull);
    });

    test('relay emitting unavailable lands controller in unavailable with reason',
        () async {
      final h = _make();
      _track(h);
      await h.controller.start();
      expect(h.controller.state, LiveSessionState.connected);

      h.relay.emitState(LiveSessionState.unavailable, reason: 'relay gone');
      await _pump();

      expect(h.controller.state, LiveSessionState.unavailable);
      expect(h.controller.unavailableReason, 'relay gone');
      expect(h.states.last, LiveSessionState.unavailable);
      expect(await h.controller.sendText('hi'), isFalse);
    });
  });

  group('transcript and audio events', () {
    test('input->user, output->assistant transcript lines; turnComplete clears queue',
        () async {
      final h = _make();
      _track(h);
      await h.controller.start();

      h.relay.emitFrame(jsonEncode(<String, dynamic>{
        'serverContent': <String, dynamic>{
          'inputTranscription': <String, dynamic>{'text': 'hello'},
        },
      }));
      h.relay.emitFrame(jsonEncode(<String, dynamic>{
        'serverContent': <String, dynamic>{
          'outputTranscription': <String, dynamic>{'text': 'hi there'},
          'turnComplete': true,
        },
      }));
      await _pump();

      expect(
        h.lines.map((l) => <String, dynamic>{'role': l.role, 'text': l.text}),
        <Map<String, dynamic>>[
          <String, dynamic>{'role': 'user', 'text': 'hello'},
          <String, dynamic>{'role': 'assistant', 'text': 'hi there'},
        ],
      );
      expect(h.player.clearQueueCalls, 1);
    });

    test('pcm chunk enqueues at relay sample rate', () async {
      final h = _make();
      _track(h);
      await h.controller.start();

      final bytes = Uint8List.fromList(<int>[5, 0, 6, 0]);
      h.relay._pcm.add(LivePcmChunk(bytes: bytes, sampleRate: 16000));
      await _pump();

      expect(h.player.enqueued.length, 1);
      expect(h.player.enqueued.single.bytes, bytes);
      expect(h.player.enqueued.single.sampleRate, 16000);
    });

    test('mic empty chunk dropped; non-empty forwarded as audio payload',
        () async {
      final mic = _FakeMic();
      final h = _make(mic: mic);
      _track(h);
      await h.controller.start();
      expect(mic.started, isTrue);
      expect(h.controller.micActive, isTrue);

      mic.chunks.add(MicChunk(
        pcm16Bytes: Uint8List(0),
        sampleRate: 16000,
        channels: 1,
      ));
      await _pump();
      expect(h.relay.sent, isEmpty);

      final pcm = Uint8List.fromList(<int>[1, 0, 2, 0]);
      mic.chunks.add(MicChunk(pcm16Bytes: pcm, sampleRate: 16000, channels: 1));
      await _pump();
      expect(h.relay.sent, <String>[jsonEncode(buildAudioPayload(pcm))]);
    });
  });

  group('stop stream-end and dispose', () {
    test('stop sends stream-end when connected + mic-active; dispose fail-soft',
        () async {
      final mic = _FakeMic();
      final h = _make(mic: mic);
      _track(h);
      await h.controller.start();
      expect(h.controller.state, LiveSessionState.connected);
      expect(h.controller.micActive, isTrue);

      await h.controller.stop();
      expect(
        h.relay.sent,
        <String>[jsonEncode(buildAudioStreamEndPayload())],
      );
      expect(mic.stopCalls, 1);
      expect(h.controller.micActive, isFalse);
      expect(h.controller.state, LiveSessionState.closed);

      // Late stop and sendText after dispose stay fail-soft.
      await h.controller.stop();
      expect(await h.controller.sendText('late'), isFalse);
      expect(h.controller.state, LiveSessionState.closed);
    });

    test('stop while connecting sends no stream-end', () async {
      final mic = _FakeMic();
      final h = _make(mic: mic);
      _track(h);
      h.relay.connectGate = Completer<LiveSessionState>();
      final starting = h.controller.start();
      await h.relay.connectEntered.future;
      await _pump();
      expect(h.controller.micActive, isFalse);
      expect(h.controller.state, isNot(LiveSessionState.connected));

      await h.controller.stop();
      expect(h.controller.state, LiveSessionState.closed);
      expect(h.relay.sent, isEmpty);
      expect(mic.stopCalls, 0);
      expect(h.controller.micActive, isFalse);

      h.relay.connectGate!.complete(LiveSessionState.connected);
      expect(await starting, LiveSessionState.closed);
      expect(h.controller.state, LiveSessionState.closed);
    });
  });
}

/// Plain [MicInput] that is not a [MicReasonProbe].
class _PlainMic implements MicInput {
  @override
  Stream<MicChunk> start() => const Stream<MicChunk>.empty();

  @override
  Future<void> stop() async {}
}
