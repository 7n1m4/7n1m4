// SPDX-License-Identifier: MIT
//
// nem200: deterministic edge-case unit tests for SttSessionController's exact
// public API (lifecycle transitions, double-start/stop idempotency, error
// handling, dispose). No socket, no audio hardware: a subclassed
// SttSessionClient and a fake MicInput drive every branch deterministically.

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:anima_control/features/speech/stt_session_controller.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/record_mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fakes.dart';

Future<void> _pump([int times = 1]) async {
  for (var i = 0; i < times; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

Future<void> _until(bool Function() cond) async {
  for (var i = 0; i < 100 && !cond(); i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

/// 20 ms mono 16 kHz PCM16 frame of constant amplitude.
MicChunk _chunk(int amplitude) {
  final data = ByteData(320 * 2);
  for (var i = 0; i < 320; i++) {
    data.setInt16(i * 2, amplitude, Endian.little);
  }
  return MicChunk(
    pcm16Bytes: data.buffer.asUint8List(),
    sampleRate: 16000,
  );
}

/// Deterministic SttSessionClient double: gated/throwing connect/send/close,
/// explicit state/frame emits, with call counters.
class _FakeSttClient extends SttSessionClient {
  _FakeSttClient(FakeChatClient daemon) : super(client: daemon);

  final StreamController<SttSessionFrame> _framesCtrl =
      StreamController<SttSessionFrame>.broadcast();
  final StreamController<SttSessionState> _statesCtrl =
      StreamController<SttSessionState>.broadcast();

  Completer<void>? connectGate;
  Object? connectError;
  SttSessionState connectResult = SttSessionState.connected;
  int connectCalls = 0;
  String? lastProviderId;
  String? lastModel;
  String? lastLanguage;

  Completer<void>? closeGate;
  Object? closeError;
  int closeCalls = 0;

  Completer<void>? sendGate;
  Object? sendError;
  bool sendResult = true;
  int sendCalls = 0;
  final List<Uint8List> sent = <Uint8List>[];

  String? reason;

  @override
  String? get unavailableReason => reason;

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
    connectCalls++;
    lastProviderId = providerId;
    lastModel = model;
    lastLanguage = language;
    _statesCtrl.add(SttSessionState.connecting);
    final gate = connectGate;
    if (gate != null) await gate.future;
    final error = connectError;
    if (error != null) throw error;
    _statesCtrl.add(connectResult);
    return connectResult;
  }

  @override
  Future<bool> sendChunk(Uint8List pcm16Bytes) async {
    sendCalls++;
    sent.add(Uint8List.fromList(pcm16Bytes));
    final gate = sendGate;
    if (gate != null) await gate.future;
    final error = sendError;
    if (error != null) throw error;
    return sendResult;
  }

  @override
  Future<void> close() async {
    closeCalls++;
    final gate = closeGate;
    if (gate != null) await gate.future;
    final error = closeError;
    if (error != null) throw error;
  }

  void emitState(SttSessionState next) => _statesCtrl.add(next);

  void emitFrame(SttSessionFrame frame) => _framesCtrl.add(frame);

  Future<void> disposeCtrls() async {
    await _framesCtrl.close();
    await _statesCtrl.close();
  }
}

class _FakeMic implements MicInput, MicReasonProbe {
  final StreamController<MicChunk> chunks =
      StreamController<MicChunk>.broadcast();
  bool started = false;
  bool stopped = false;
  String? reason;
  Object? stopError;

  @override
  String? get micUnavailableReason => reason;

  @override
  Stream<MicChunk> start() {
    started = true;
    return chunks.stream;
  }

  @override
  Future<void> stop() async {
    stopped = true;
    final error = stopError;
    if (error != null) throw error;
  }
}

class _PlainMic implements MicInput {
  final StreamController<MicChunk> chunks =
      StreamController<MicChunk>.broadcast();

  @override
  Stream<MicChunk> start() => chunks.stream;

  @override
  Future<void> stop() async {}
}

/// Wires a controller to a fake client + fake mic and registers cleanup.
class _Rig {
  _Rig({MicInput? mic, bool withClient = true}) {
    fake = _FakeSttClient(daemon);
    controller = SttSessionController(
      client: withClient ? fake : null,
      mic: mic,
    );
  }

  final FakeChatClient daemon = FakeChatClient();
  late final _FakeSttClient fake;
  late final SttSessionController controller;
  final List<SttSessionState> states = <SttSessionState>[];
  final List<SttTranscriptLine> lines = <SttTranscriptLine>[];
  final List<StreamSubscription<dynamic>> subs = <StreamSubscription<dynamic>>[];

  void track() {
    subs.add(controller.stateStream.listen(states.add));
    subs.add(controller.transcripts.listen(lines.add));
  }

  void addCleanup({Future<void> Function()? extra}) {
    addTearDown(() async {
      for (final sub in subs) {
        await sub.cancel();
      }
      await controller.dispose();
      await fake.disposeCtrls();
      daemon.dispose();
      if (extra != null) await extra();
    });
  }

  Future<SttSessionState> startConnected() async {
    track();
    final result = await controller.start();
    await _pump();
    return result;
  }
}

SttSessionFrame _frame({
  required SttSessionFrameKind kind,
  required String text,
  String? error,
}) =>
    SttSessionFrame(
      sessionId: 's1',
      kind: kind,
      text: text,
      error: error,
    );

void main() {
  group('SttSessionController public API edge cases', () {
    test('null client: start lands in unavailable, stop lands in closed', () async {
      final rig = _Rig(withClient: false);
      rig.addCleanup();
      rig.track();

      expect(await rig.controller.start(), SttSessionState.unavailable);
      expect(rig.controller.state, SttSessionState.unavailable);
      expect(rig.controller.unavailableReason, isNull);
      expect(rig.controller.interimText, '');
      expect(rig.controller.micActive, isFalse);
      expect(rig.states, <SttSessionState>[SttSessionState.unavailable]);

      await rig.controller.stop();
      await _pump();
      expect(rig.controller.state, SttSessionState.closed);
      expect(
        rig.states,
        <SttSessionState>[
          SttSessionState.unavailable,
          SttSessionState.closed,
        ],
      );
    });

    test('double start while connecting and while connected is idempotent', () async {
      final mic = _FakeMic();
      final rig = _Rig(mic: mic);
      rig.addCleanup(extra: () => mic.chunks.close());
      rig.track();
      rig.fake.connectGate = Completer<void>();

      final starting = rig.controller.start(
        providerId: 'deepgram-transcription',
        model: 'nova-3',
        language: 'en',
      );
      await _until(() => rig.controller.state == SttSessionState.connecting);
      expect(await rig.controller.start(), SttSessionState.connecting);
      expect(rig.fake.connectCalls, 1);
      expect(rig.fake.lastProviderId, 'deepgram-transcription');
      expect(rig.fake.lastModel, 'nova-3');
      expect(rig.fake.lastLanguage, 'en');

      rig.fake.connectGate!.complete();
      expect(await starting, SttSessionState.connected);
      await _pump();
      expect(mic.started, isTrue);
      expect(rig.controller.state, SttSessionState.connected);
      expect(rig.controller.micActive, isTrue);

      expect(await rig.controller.start(), SttSessionState.connected);
      expect(rig.fake.connectCalls, 1);
      expect(rig.controller.state, SttSessionState.connected);
    });

    test('double stop converges to closed and never re-emits closed', () async {
      final rig = _Rig();
      rig.addCleanup();
      rig.track();

      expect(await rig.startConnected(), SttSessionState.connected);
      expect(rig.states, contains(SttSessionState.connected));

      final first = rig.controller.stop();
      await _until(() => rig.fake.closeCalls >= 1);
      final second = rig.controller.stop();
      await _until(() => rig.fake.closeCalls >= 2);
      rig.fake.closeGate = null;
      await first;
      await second;
      await _pump();

      expect(rig.controller.state, SttSessionState.closed);
      expect(rig.fake.closeCalls, 2);
      expect(rig.controller.micActive, isFalse);
      expect(
        rig.states.where((s) => s == SttSessionState.unavailable).isEmpty,
        isTrue,
        reason: 'stop must never surface unavailable',
      );
      expect(
        rig.states.where((s) => s == SttSessionState.connected).last,
        SttSessionState.connected,
      );
    });

    test('stop superseded by a later stop does not emit unavailable',
        () async {
      final rig = _Rig();
      rig.addCleanup();
      rig.track();

      expect(await rig.startConnected(), SttSessionState.connected);
      rig.fake.closeGate = Completer<void>();

      final first = rig.controller.stop();
      await _until(() => rig.fake.closeCalls >= 1);
      final second = rig.controller.stop();
      await _until(() => rig.fake.closeCalls >= 2);
      rig.fake.closeGate!.complete();
      await first;
      await second;
      await _pump();

      expect(rig.controller.state, SttSessionState.closed);
      expect(rig.states, isNot(contains(SttSessionState.unavailable)));
      expect(rig.states.last, SttSessionState.closed);
      expect(rig.controller.micActive, isFalse);
    });

    test('stop supersedes a throwing connect, staying closed not unavailable',
        () async {
      final rig = _Rig();
      rig.addCleanup();
      rig.track();
      rig.fake.connectGate = Completer<void>();
      rig.fake.connectError = StateError('connect exploded');
      rig.fake.reason = 'daemon unreachable';

      final starting = rig.controller.start();
      await _until(() => rig.controller.state == SttSessionState.connecting);
      await rig.controller.stop();
      expect(rig.controller.state, SttSessionState.closed);
      expect(rig.states, isNot(contains(SttSessionState.unavailable)));

      rig.fake.connectGate!.complete();
      expect(await starting, SttSessionState.closed);
      await _pump();
      expect(rig.controller.state, SttSessionState.closed);
      expect(rig.states, isNot(contains(SttSessionState.unavailable)));
    });

    test('sendChunk returning false lands in unavailable, clears interim, sets reason',
        () async {
      final mic = _FakeMic();
      final rig = _Rig(mic: mic);
      rig.addCleanup(extra: () => mic.chunks.close());
      rig.track();

      expect(await rig.startConnected(), SttSessionState.connected);
      rig.fake.emitFrame(
        _frame(kind: SttSessionFrameKind.interim, text: 'partial words'),
      );
      await _pump();
      expect(rig.controller.interimText, 'partial words');

      rig.fake.reason = 'send rejected';
      rig.fake.sendResult = false;
      mic.chunks.add(_chunk(9000));
      await _pump();

      expect(rig.controller.state, SttSessionState.unavailable);
      expect(rig.controller.unavailableReason, 'send rejected');
      expect(rig.controller.interimText, '');
      expect(rig.controller.micActive, isFalse);
    });

    test('sendChunk throwing lands in unavailable', () async {
      final mic = _FakeMic();
      final rig = _Rig(mic: mic);
      rig.addCleanup(extra: () => mic.chunks.close());

      expect(await rig.startConnected(), SttSessionState.connected);
      rig.fake.reason = 'send exploded';
      rig.fake.sendError = StateError('send exploded');

      mic.chunks.add(_chunk(9000));
      await _pump();

      expect(rig.controller.state, SttSessionState.unavailable);
      expect(rig.controller.unavailableReason, 'send exploded');
      expect(rig.controller.micActive, isFalse);
    });

    test('mic chunks drop while not connected and when empty, forward when connected',
        () async {
      final mic = _FakeMic();
      final rig = _Rig(mic: mic);
      rig.addCleanup(extra: () => mic.chunks.close());

      expect(await rig.startConnected(), SttSessionState.connected);
      expect(rig.controller.micActive, isTrue);

      rig.fake.emitState(SttSessionState.connecting);
      await _pump();
      mic.chunks.add(_chunk(9000));
      await _pump();
      expect(rig.fake.sent, isEmpty);

      rig.fake.emitState(SttSessionState.connected);
      await _pump();
      mic.chunks.add(MicChunk(pcm16Bytes: Uint8List(0), sampleRate: 16000));
      await _pump();
      expect(rig.fake.sent, isEmpty);

      final loud = _chunk(9000);
      mic.chunks.add(loud);
      await _pump();
      expect(rig.fake.sent, <Uint8List>[loud.pcm16Bytes]);
      expect(rig.controller.state, SttSessionState.connected);
    });

    test('stop fail-softs when mic.stop throws, still lands closed', () async {
      final mic = _FakeMic()..stopError = StateError('mic stop exploded');
      final rig = _Rig(mic: mic);
      rig.addCleanup(extra: () => mic.chunks.close());

      expect(await rig.startConnected(), SttSessionState.connected);
      expect(rig.controller.micActive, isTrue);

      await rig.controller.stop();
      expect(rig.controller.state, SttSessionState.closed);
      expect(rig.controller.micActive, isFalse);
      expect(mic.stopped, isTrue);
      expect(rig.fake.closeCalls, 1);
    });

    test('dispose stops the session and closes both streams', () async {
      final rig = _Rig();
      rig.addCleanup();
      var statesDone = false;
      var transcriptsDone = false;
      rig.subs.add(
        rig.controller.stateStream.listen(
          rig.states.add,
          onDone: () => statesDone = true,
        ),
      );
      rig.subs.add(
        rig.controller.transcripts.listen(
          rig.lines.add,
          onDone: () => transcriptsDone = true,
        ),
      );

      expect(await rig.controller.start(), SttSessionState.connected);
      await _pump();
      await rig.controller.dispose();
      await _pump();

      expect(rig.controller.state, SttSessionState.closed);
      expect(statesDone, isTrue);
      expect(transcriptsDone, isTrue);
    });

    test('micUnavailableReason surfaces only through the probe interface',
        () async {
      final mic = _FakeMic()..reason = 'Microphone permission denied.';
      final probed = _Rig(mic: mic);
      probed.addCleanup(extra: () => mic.chunks.close());
      expect(
        probed.controller.micUnavailableReason,
        'Microphone permission denied.',
      );

      final plainMic = _PlainMic();
      final plain = _Rig(mic: plainMic);
      plain.addCleanup(extra: () => plainMic.chunks.close());
      expect(plain.controller.micUnavailableReason, isNull);
      expect(plain.controller.micActive, isFalse);

      final noMic = _Rig();
      noMic.addCleanup();
      expect(noMic.controller.micUnavailableReason, isNull);
      expect(noMic.controller.micActive, isFalse);
    });
  });
}
