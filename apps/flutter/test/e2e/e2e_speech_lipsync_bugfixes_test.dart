// SPDX-License-Identifier: MIT
//
// Phase-4 Red->Green regression suite for speech, lip-sync, live-session, and
// STT-session runtime bugs:
// - P1-1: SpeechIntentQueue duplicate-ID orphan & hung-sink abort race
// - P1-2: LipSyncController/LipSyncGenerator zero-RMS reset frame on stop &
//         monotonic seq across consecutive utterances
// - P1-11: LiveSessionRelayClient pre-subscribe frame drop & failed-connect
//          rollback
// - P1-12: SttSessionController unawaited sends across close boundary

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/live_session_client.dart';
import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:anima_control/features/speech/stt_session_controller.dart';
import 'package:anima_control/features/speech/vad_gate.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/speech.dart';
import 'package:anima_control/ui/lip_sync_controller.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fakes.dart';

Future<void> _pump([int times = 6]) async {
  for (var i = 0; i < times; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

class _GatedPcmSource implements PcmSource {
  final Completer<void> gate = Completer<void>();

  @override
  int get sampleRate => 100;

  @override
  int get channels => 1;

  @override
  Stream<double> open() async* {
    for (var i = 0; i < 5; i++) {
      yield 0.5;
    }
    await gate.future;
    for (var i = 0; i < 5; i++) {
      yield 0.5;
    }
  }
}

class _StubEngine extends TtsEngine {
  @override
  String get id => 'stub-bugfix-engine';

  @override
  int get sampleRate => 100;

  @override
  Future<Float32List> synthesize(String text) async => Float32List(0);

  @override
  void dispose() {}
}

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

Future<(ScriptedTransport, DaemonClient, LiveSessionRelayClient)>
_connectedLiveHarness() async {
  final transport = ScriptedTransport();
  final client = DaemonClient(
    transportFactory: () => transport,
    authTimeout: const Duration(seconds: 2),
    rpcTimeout: const Duration(seconds: 2),
  );
  final relay = LiveSessionRelayClient(client: client);

  final connecting = client.connect(const ConnectionSettings(authToken: 'tok'));
  await _pump(2);
  transport.receive('{"type":"auth","ok":true}');
  await _pump(2);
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

  for (var i = 0; i < 4; i++) {
    await _pump(2);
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
  await _pump(2);
  transport.sent.clear();
  return (transport, client, relay);
}

Future<Map<String, dynamic>> _answerNextRpc(
  ScriptedTransport transport, {
  required bool ok,
  Map<String, dynamic>? data,
  String code = 'rpc_error',
  String message = 'rpc failed',
}) async {
  await _pump(2);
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
  await _pump(2);
  return frame;
}

void _injectLiveFrame(
  ScriptedTransport transport,
  String sessionId,
  String message, {
  int seq = 1,
}) {
  transport.receive(
    jsonEncode(<String, dynamic>{
      'type': 'event',
      'topic': 'live_session.frame',
      'data': <String, dynamic>{
        'sessionId': sessionId,
        'message': message,
        'seq': seq,
        'ts_ms': 1700000000000 + seq,
      },
    }),
  );
}

MicChunk _pcmChunk(int amplitude, {int tag = 0}) {
  final data = ByteData(320 * 2);
  for (var i = 0; i < 320; i++) {
    data.setInt16(i * 2, amplitude, Endian.little);
  }
  final bytes = data.buffer.asUint8List();
  if (tag != 0) bytes[0] = tag;
  return MicChunk(pcm16Bytes: bytes, sampleRate: 16000);
}

/// Mic whose subscription cancel can be gated on a Completer while still
/// emitting buffered chunks synchronously into the stream.
class _GatedCancelMic implements MicInput {
  final StreamController<MicChunk> _inner =
      StreamController<MicChunk>.broadcast();
  Completer<void>? cancelGate;
  bool cancelEntered = false;
  StreamController<MicChunk>? _activeCtrl;

  void emit(MicChunk chunk) => _inner.add(chunk);

  @override
  Stream<MicChunk> start() {
    StreamSubscription<MicChunk>? sub;
    late final StreamController<MicChunk> ctrl;
    ctrl = StreamController<MicChunk>(
      onListen: () {
        sub = _inner.stream.listen(ctrl.add);
      },
      onCancel: () async {
        cancelEntered = true;
        final gate = cancelGate;
        if (gate != null) await gate.future;
        await sub?.cancel();
      },
    );
    _activeCtrl = ctrl;
    return ctrl.stream;
  }

  /// Delivers a chunk directly into the live controller stream even after
  /// cancel has begun (simulating an async hardware buffer flush during stop).
  void emitDirectly(MicChunk chunk) {
    final ctrl = _activeCtrl;
    if (ctrl != null && !ctrl.isClosed) ctrl.add(chunk);
  }

  @override
  Future<void> stop() async {}

  Future<void> dispose() async {
    await _inner.close();
  }
}

class _TrackingSttClient extends SttSessionClient {
  _TrackingSttClient(FakeChatClient daemon, {this.onSend})
    : super(client: daemon);

  final void Function(int count)? onSend;
  final StreamController<SttSessionFrame> _framesCtrl =
      StreamController<SttSessionFrame>.broadcast();
  final StreamController<SttSessionState> _statesCtrl =
      StreamController<SttSessionState>.broadcast();
  final List<Uint8List> sent = <Uint8List>[];

  @override
  Stream<SttSessionFrame> get frames => _framesCtrl.stream;

  @override
  Stream<SttSessionState> get stateStream => _statesCtrl.stream;

  @override
  Future<SttSessionState> connect({
    String? providerId,
    String? model,
    String? language,
  }) async {
    _statesCtrl.add(SttSessionState.connecting);
    _statesCtrl.add(SttSessionState.connected);
    return SttSessionState.connected;
  }

  @override
  Future<bool> sendChunk(Uint8List pcm16Bytes) async {
    sent.add(Uint8List.fromList(pcm16Bytes));
    onSend?.call(sent.length);
    return true;
  }

  @override
  Future<void> close() async {}

  Future<void> disposeCtrls() async {
    await _framesCtrl.close();
    await _statesCtrl.close();
  }
}

void main() {
  group('P1-1 SpeechIntentQueue duplicate-ID orphan & abort race', () {
    test(
      'duplicate intentId aborts/cancels superseded pending intent instead of orphaning it',
      () async {
        final blockerGate = Completer<void>();
        final spoken = <String>[];
        final queue = SpeechIntentQueue(
          sink: (text, {abort}) async {
            spoken.add(text);
            if (text == 'blocker') await blockerGate.future;
          },
        );

        queue.openIntent(text: 'blocker', intentId: 'blocker');
        final firstDup = queue.openIntent(text: 'first-dup', intentId: 'dup');
        final secondDup = queue.openIntent(text: 'second-dup', intentId: 'dup');

        // Superseded intent must be canceled and aborted immediately, not left
        // alive in _pending after _intents['dup'] is overwritten.
        expect(firstDup.canceled, isTrue);
        expect(firstDup.abort.isAborted, isTrue);
        expect(secondDup.canceled, isFalse);

        blockerGate.complete();
        await _pump(10);

        expect(spoken, <String>['blocker', 'second-dup']);
      },
    );

    test(
      'cancelIntent and stopAll unblock the queue promptly when a slow sink never resolves',
      () async {
        final neverResolves1 = Completer<void>();
        final neverResolves2 = Completer<void>();
        final nextStarted = Completer<void>();
        final afterStopStarted = Completer<void>();
        final spoken = <String>[];
        final errors = <Object>[];

        final queue = SpeechIntentQueue(
          sink: (text, {abort}) async {
            spoken.add(text);
            if (text == 'hung-1') return neverResolves1.future;
            if (text == 'next') {
              if (!nextStarted.isCompleted) nextStarted.complete();
              return neverResolves2.future;
            }
            if (text == 'after-stop') {
              if (!afterStopStarted.isCompleted) afterStopStarted.complete();
            }
          },
          onError: (e, _) => errors.add(e),
        );

        final hung = queue.openIntent(text: 'hung-1', intentId: 'h1');
        queue.openIntent(text: 'next', intentId: 'n1');
        expect(spoken, <String>['hung-1']);

        // Cancel hung-1 WITHOUT ever resolving neverResolves1: 'next' must run.
        queue.cancelIntent(hung.intentId);
        expect(hung.canceled, isTrue);
        expect(hung.abort.isAborted, isTrue);

        await nextStarted.future.timeout(const Duration(seconds: 1));
        expect(spoken, <String>['hung-1', 'next']);

        // stopAll() while 'next' is hung must also unblock cleanly so a fresh
        // intent starts promptly without waiting on neverResolves2.
        queue.stopAll();
        queue.openIntent(text: 'after-stop');
        await afterStopStarted.future.timeout(const Duration(seconds: 1));
        expect(spoken, <String>['hung-1', 'next', 'after-stop']);

        // Late error from an already-aborted sink must not throw unhandled or
        // spuriously fire onError.
        neverResolves1.completeError(StateError('late aborted failure'));
        await _pump();
        expect(errors, isEmpty);
      },
    );
  });

  group('P1-2 LipSync zero-RMS reset frame on stop & monotonic seq', () {
    test(
      'LipSyncController.stop() emits a zero-RMS reset frame and keeps seq monotonic across consecutive utterances',
      () async {
        final controller = LipSyncController(
          actorId: 'pet',
          engine: _StubEngine(),
        );
        addTearDown(controller.dispose);

        final accepted = <LipSyncRmsData>[];
        int? lastSeq;
        final firstFrame = Completer<void>();
        final sub = controller.frames.listen((frame) {
          if (lastSeq != null && frame.seq <= lastSeq!) return;
          lastSeq = frame.seq;
          accepted.add(frame);
          if (!firstFrame.isCompleted) firstFrame.complete();
        });
        addTearDown(sub.cancel);

        final gated = _GatedPcmSource();
        final feeding = controller.feed(gated);
        await firstFrame.future;
        expect(accepted.single.level, closeTo(0.5, 1e-9));
        expect(accepted.single.seq, 0);

        // Stopping while mouth is open must emit a trailing zero-RMS reset
        // frame so the mouth closes cleanly.
        controller.stop();
        // Second stop when mouth is already closed must not emit a duplicate.
        controller.stop();
        gated.gate.complete();
        await feeding;
        await _pump();

        expect(accepted, hasLength(2));
        expect(accepted.last.level, 0.0);
        expect(accepted.last.seq, 1);

        // Next utterance must advance seq monotonically past the reset frame.
        await controller.feed(
          MemoryPcmSource(
            sampleRate: 100,
            channels: 1,
            samples: List<double>.filled(5, 0.8),
          ),
        );
        await _pump();

        expect(accepted.map((f) => f.seq).toList(), <int>[0, 1, 2]);
        expect(accepted.last.level, closeTo(0.8, 1e-9));
      },
    );

    test(
      'LipSyncGenerator(emitResetOnDone: true) and LipSyncController(emitResetOnComplete: true) close mouth cleanly with monotonic seq across utterances',
      () async {
        var tick = 1000;
        DateTime fakeNow() => DateTime.fromMillisecondsSinceEpoch(tick += 10);

        final gen1 = LipSyncGenerator(
          actorId: 'pet',
          source: MemoryPcmSource(
            sampleRate: 100,
            channels: 1,
            samples: List<double>.filled(5, 0.6),
          ),
          abort: AbortHandle(),
          now: fakeNow,
          emitResetOnDone: true,
        );
        final firstFrames = await gen1.frames().toList();
        expect(firstFrames.map((f) => f.seq).toList(), <int>[0, 1]);
        expect(firstFrames.first.level, closeTo(0.6, 1e-9));
        expect(firstFrames.last.level, 0.0);
        expect(gen1.nextSeq, 2);

        // Utterance already ending in silence must not emit a duplicate 0.0.
        final genSilent = LipSyncGenerator(
          actorId: 'pet',
          source: MemoryPcmSource(
            sampleRate: 100,
            channels: 1,
            samples: List<double>.filled(5, 0.0),
          ),
          abort: AbortHandle(),
          now: fakeNow,
          seqOffset: gen1.nextSeq,
          emitResetOnDone: true,
        );
        final silentFrames = await genSilent.frames().toList();
        expect(silentFrames.map((f) => f.seq).toList(), <int>[2]);
        expect(silentFrames.single.level, 0.0);

        // Controller with emitResetOnComplete emits trailing 0.0 after each
        // non-zero utterance and keeps seq strictly increasing across utterances.
        final controller = LipSyncController(
          actorId: 'pet',
          engine: _StubEngine(),
          now: fakeNow,
          emitResetOnComplete: true,
        );
        addTearDown(controller.dispose);
        final received = <LipSyncRmsData>[];
        final sub = controller.frames.listen(received.add);
        addTearDown(sub.cancel);

        await controller.feed(
          MemoryPcmSource(
            sampleRate: 100,
            channels: 1,
            samples: List<double>.filled(5, 0.5),
          ),
        );
        await controller.feed(
          MemoryPcmSource(
            sampleRate: 100,
            channels: 1,
            samples: List<double>.filled(5, 0.75),
          ),
        );
        await _pump();

        expect(received.map((f) => f.seq).toList(), <int>[0, 1, 2, 3]);
        expect(received.map((f) => f.level).toList(), <Matcher>[
          closeTo(0.5, 1e-9),
          equals(0.0),
          closeTo(0.75, 1e-9),
          equals(0.0),
        ]);
      },
    );
  });

  group('P1-11 LiveSessionRelayClient pre-subscribe frame drop & rollback', () {
    test(
      'immediate frame emitted during connect before frames listener attaches is preserved and delivered',
      () async {
        final (transport, client, relay) = await _connectedLiveHarness();
        addTearDown(() async {
          client.dispose();
          await relay.dispose();
        });

        final pcm = Uint8List.fromList(<int>[1, 2, 3, 4]);
        final earlyPayload = jsonEncode(<String, dynamic>{
          'setupComplete': <String, dynamic>{},
          'serverContent': <String, dynamic>{
            'modelTurn': <String, dynamic>{
              'parts': <dynamic>[
                <String, dynamic>{
                  'inlineData': <String, dynamic>{
                    'mimeType': 'audio/pcm;rate=24000',
                    'data': base64Encode(pcm),
                  },
                },
              ],
            },
          },
        });

        final connecting = relay.connect(sessionId: 'sess-early');
        await _answerNextRpc(transport, ok: true); // event.subscribe
        // Daemon emits an immediate frame right before live_session.connect
        // reply arrives, while caller has not attached relay.frames.listen yet.
        _injectLiveFrame(transport, 'sess-early', earlyPayload, seq: 1);
        await _pump(2);
        await _answerNextRpc(
          transport,
          ok: true,
          data: <String, dynamic>{'sessionId': 'sess-early', 'connected': true},
        );
        expect(await connecting, LiveSessionState.connected);

        final frames = <LiveSessionFrame>[];
        final chunks = <LivePcmChunk>[];
        final fSub = relay.frames.listen(frames.add);
        final cSub = relay.pcmChunks.listen(chunks.add);
        addTearDown(fSub.cancel);
        addTearDown(cSub.cancel);
        await _pump();

        expect(frames, hasLength(1));
        expect(frames.single.sessionId, 'sess-early');
        expect(frames.single.message, earlyPayload);
        expect(chunks, hasLength(1));
        expect(chunks.single.bytes, pcm);
      },
    );

    test(
      'early frame emitted during connect is rolled back and never delivered if live_session.connect fails',
      () async {
        final (transport, client, relay) = await _connectedLiveHarness();
        addTearDown(() async {
          client.dispose();
          await relay.dispose();
        });

        final frames = <LiveSessionFrame>[];
        final fSub = relay.frames.listen(frames.add);
        addTearDown(fSub.cancel);

        final connecting = relay.connect(sessionId: 'sess-fail');
        await _answerNextRpc(transport, ok: true); // event.subscribe
        _injectLiveFrame(transport, 'sess-fail', '{"setupComplete":{}}');
        await _pump(2);
        await _answerNextRpc(
          transport,
          ok: false,
          code: 'no_google_key',
          message: 'no Google API key',
        );

        expect(await connecting, LiveSessionState.unavailable);
        await _pump();
        expect(frames, isEmpty);
        expect(relay.sessionId, isNull);
      },
    );

    test(
      'pre-attached listener receives early frames in order once live_session.connect succeeds',
      () async {
        final (transport, client, relay) = await _connectedLiveHarness();
        addTearDown(() async {
          client.dispose();
          await relay.dispose();
        });

        final frames = <LiveSessionFrame>[];
        final fSub = relay.frames.listen(frames.add);
        addTearDown(fSub.cancel);

        final connecting = relay.connect(sessionId: 'sess-pre');
        await _answerNextRpc(transport, ok: true); // event.subscribe
        _injectLiveFrame(transport, 'sess-pre', '{"setupComplete":{}}', seq: 1);
        await _pump(2);
        // Not emitted before connect settles (preserves rollback semantics).
        expect(frames, isEmpty);

        await _answerNextRpc(
          transport,
          ok: true,
          data: <String, dynamic>{'sessionId': 'sess-pre', 'connected': true},
        );
        expect(await connecting, LiveSessionState.connected);
        await _pump();

        expect(frames, hasLength(1));
        expect(frames.single.message, '{"setupComplete":{}}');

        // Subsequent frames preserve strict ordering after early flush.
        _injectLiveFrame(transport, 'sess-pre', '{"turnComplete":{}}', seq: 2);
        await _pump();
        expect(frames.map((f) => f.seq).toList(), <int>[1, 2]);
      },
    );
  });

  group('P1-12 SttSessionController unawaited sends across close', () {
    test(
      'mic chunks arriving while stop() is awaiting cancel/close never fire stt_session.send',
      () async {
        final daemon = FakeChatClient();
        final sttClient = _TrackingSttClient(daemon);
        final mic = _GatedCancelMic();
        final controller = SttSessionController(client: sttClient, mic: mic);
        addTearDown(() async {
          await controller.dispose();
          await sttClient.disposeCtrls();
          await mic.dispose();
          daemon.dispose();
        });

        expect(await controller.start(), SttSessionState.connected);
        await _pump();

        // One chunk while connected must forward normally.
        mic.emit(_pcmChunk(9000));
        await _pump();
        expect(sttClient.sent, hasLength(1));

        // Hold mic cancel open so stop() is mid-flight while _state is still
        // connected; chunks arriving now must be blocked by generation/closing.
        mic.cancelGate = Completer<void>();
        final stopping = controller.stop();
        await _pump(2);
        expect(mic.cancelEntered, isTrue);

        mic.emitDirectly(_pcmChunk(9000));
        mic.emitDirectly(_pcmChunk(9000));
        await _pump(2);
        expect(
          sttClient.sent,
          hasLength(1),
          reason: 'no stt_session.send may fire after stop() begins',
        );

        mic.cancelGate!.complete();
        await stopping;
        expect(controller.state, SttSessionState.closed);
        expect(sttClient.sent, hasLength(1));
      },
    );

    test(
      'stop() called synchronously during multi-chunk VAD flush halts remaining sends',
      () async {
        final daemon = FakeChatClient();
        late final SttSessionController controller;
        final sttClient = _TrackingSttClient(
          daemon,
          onSend: (count) {
            if (count == 1) unawaited(controller.stop());
          },
        );
        final mic = _GatedCancelMic();
        final vad = VadGate(
          entryLevel: 0.2,
          exitLevel: 0.1,
          preRoll: const Duration(milliseconds: 80),
        );
        controller = SttSessionController(
          client: sttClient,
          mic: mic,
          vadGate: vad,
        );
        addTearDown(() async {
          await controller.dispose();
          await sttClient.disposeCtrls();
          await mic.dispose();
          daemon.dispose();
        });

        expect(await controller.start(), SttSessionState.connected);
        await _pump();

        // Buffer 2 silent pre-roll frames, then trigger speech (3 chunks total).
        mic.emit(_pcmChunk(0, tag: 1));
        mic.emit(_pcmChunk(0, tag: 2));
        await _pump();
        expect(sttClient.sent, isEmpty);

        // First sendChunk inside the VAD flush triggers stop(); chunks 2 and 3
        // in the same loop must NOT be sent.
        mic.emit(_pcmChunk(9000, tag: 3));
        await _pump(10);

        expect(sttClient.sent, hasLength(1));
        expect(controller.state, SttSessionState.closed);
      },
    );
  });
}
