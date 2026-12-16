// SPDX-License-Identifier: MIT
//
// Targeted tests for SttSessionController branches missed by the existing
// stt_session_section / vad_gate suites: null client, start-while-connecting,
// superseded connect/send/stop generations, throwing connect/close/mic-stop,
// send failure and send error, error frames, and frames after unavailable.
// A subclassed SttSessionClient gives deterministic gates/errors the real
// (never-throwing) client cannot produce; no network, no audio hardware.

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:anima_control/features/speech/stt_session_controller.dart';
import 'package:anima_control/features/speech/vad_gate.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/record_mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fakes.dart';

Future<void> _pump([int times = 3]) async {
  for (var i = 0; i < times; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

Future<void> _until(bool Function() cond) async {
  for (var i = 0; i < 60 && !cond(); i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

/// 20 ms mono 16 kHz PCM16 frame of constant amplitude.
MicChunk _chunk(int amplitude) {
  final data = ByteData(320 * 2);
  for (var i = 0; i < 320; i++) {
    data.setInt16(i * 2, amplitude, Endian.little);
  }
  return MicChunk(pcm16Bytes: data.buffer.asUint8List(), sampleRate: 16000);
}

/// Stream wrapper whose subscriptions can be held (or made to throw) on
/// cancel, so tests can freeze a `_cancelSubs`/`_stopMic` await mid-flight.
/// Built on a forwarding [StreamController] so the returned subscriptions
/// are real SDK ones (no hand-rolled [StreamSubscription] to fight).
class _GatedStream<T> extends Stream<T> {
  _GatedStream(this._source, {
    this.gateOf,
    this.errorOf,
    this.onCancelEntered,
  });

  final Stream<T> _source;
  final Completer<void>? Function()? gateOf;
  final Object? Function()? errorOf;
  final void Function()? onCancelEntered;

  @override
  StreamSubscription<T> listen(
    void Function(T event)? onData, {
    Function? onError,
    void Function()? onDone,
    bool? cancelOnError,
  }) {
    StreamSubscription<T>? forward;
    late final StreamController<T> ctrl;
    ctrl = StreamController<T>(
      onListen: () {
        forward = _source.listen(
          ctrl.add,
          onError: ctrl.addError,
          onDone: ctrl.close,
        );
      },
      onCancel: () async {
        onCancelEntered?.call();
        final gate = gateOf?.call();
        if (gate != null) await gate.future;
        final error = errorOf?.call();
        if (error != null) throw error;
        await forward?.cancel();
      },
    );
    return ctrl.stream.listen(
      onData,
      onError: onError,
      onDone: onDone,
      cancelOnError: cancelOnError,
    );
  }
}

/// Deterministic SttSessionClient double: gated/throwing connect, send and
/// close, controllable cancel on its streams, explicit state/frame emits.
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
  Completer<void>? cancelGate;
  Object? cancelError;
  int cancelEntered = 0;

  @override
  String? get unavailableReason => reason;

  @override
  Stream<SttSessionFrame> get frames => _GatedStream<SttSessionFrame>(
    _framesCtrl.stream,
    gateOf: () => cancelGate,
    errorOf: () => cancelError,
    onCancelEntered: () => cancelEntered++,
  );

  @override
  Stream<SttSessionState> get stateStream =>
      _GatedStream<SttSessionState>(
        _statesCtrl.stream,
        gateOf: () => cancelGate,
        errorOf: () => cancelError,
        onCancelEntered: () => cancelEntered++,
      );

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
  bool cancelled = false;
  String? reason;
  Object? stopError;
  Object? cancelError;

  @override
  String? get micUnavailableReason => reason;

  @override
  Stream<MicChunk> start() {
    started = true;
    return _GatedStream<MicChunk>(
      chunks.stream,
      errorOf: () => cancelError,
      onCancelEntered: () => cancelled = true,
    );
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
  _Rig({MicInput? mic, VadGate? vadGate, bool withClient = true}) {
    fake = _FakeSttClient(daemon);
    // Stream-only observation: callbacks would double-count every emit.
    controller = SttSessionController(
      client: withClient ? fake : null,
      mic: mic,
      vadGate: vadGate,
    );
  }

  final FakeChatClient daemon = FakeChatClient();
  late final _FakeSttClient fake;
  late final SttSessionController controller;
  final List<SttSessionState> states = <SttSessionState>[];
  final List<SttTranscriptLine> lines = <SttTranscriptLine>[];
  final List<StreamSubscription<dynamic>> subs =
      <StreamSubscription<dynamic>>[];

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
}) => SttSessionFrame(
  sessionId: 's1',
  kind: kind,
  text: text,
  error: error,
);

void main() {
  test('null client: start lands in unavailable, stop lands in closed', () async {
    final rig = _Rig(withClient: false);
    rig.addCleanup();
    rig.track();

    expect(await rig.controller.start(), SttSessionState.unavailable);
    expect(rig.controller.state, SttSessionState.unavailable);
    // No client to read a reason from.
    expect(rig.controller.unavailableReason, isNull);
    expect(rig.controller.interimText, '');
    expect(rig.states, <SttSessionState>[SttSessionState.unavailable]);

    await rig.controller.stop();
    await _pump();
    expect(rig.controller.state, SttSessionState.closed);
    expect(rig.states, <SttSessionState>[
      SttSessionState.unavailable,
      SttSessionState.closed,
    ]);
  });

  test('start while connecting and while connected is a no-op', () async {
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

    expect(await rig.controller.start(), SttSessionState.connected);
    expect(rig.fake.connectCalls, 1);
  });

  test('start superseded during its cancel window never connects', () async {
    final rig = _Rig();
    rig.addCleanup();
    rig.track();

    // stop() bumps the generation synchronously, before start()'s
    // awaited _cancelSubs resumes, so start must bail out untouched.
    final starting = rig.controller.start();
    final stopping = rig.controller.stop();
    final superseded = await starting;
    expect(
      superseded,
      anyOf(SttSessionState.idle, SttSessionState.closed),
    );
    await stopping;
    expect(rig.fake.connectCalls, 0);
    expect(rig.controller.state, SttSessionState.closed);
  });

  test('connect throwing in the current generation lands in unavailable '
      'with the client reason', () async {
    final rig = _Rig();
    rig.addCleanup();
    rig.track();
    rig.fake.connectGate = Completer<void>();
    rig.fake.connectError = StateError('connect exploded');
    rig.fake.reason = 'daemon unreachable';

    final starting = rig.controller.start();
    await _until(() => rig.controller.state == SttSessionState.connecting);
    rig.fake.connectGate!.complete();

    expect(await starting, SttSessionState.unavailable);
    await _pump();
    expect(rig.controller.state, SttSessionState.unavailable);
    expect(rig.controller.unavailableReason, 'daemon unreachable');
    expect(rig.controller.interimText, '');
    expect(rig.states, <SttSessionState>[
      SttSessionState.connecting,
      SttSessionState.unavailable,
    ]);
  });

  test('connect throwing right after async connecting cancels subs and stays '
      'unavailable', () async {
    final rig = _Rig();
    rig.addCleanup();
    rig.track();
    // No connectGate: _FakeSttClient.connect adds SttSessionState.connecting
    // to the broadcast stream (delivered asynchronously) and immediately throws.
    rig.fake.connectError = StateError('immediate connect failure');
    rig.fake.reason = 'daemon offline';

    final result = await rig.controller.start();
    // Pump microtasks so any uncancelled async connecting event would arrive.
    await _pump(5);

    expect(result, SttSessionState.unavailable);
    expect(rig.controller.state, SttSessionState.unavailable);
    expect(rig.controller.unavailableReason, 'daemon offline');
    expect(rig.states, <SttSessionState>[SttSessionState.unavailable]);

    // Subscriptions must be cancelled: subsequent client events must not
    // overwrite state or leak transcript frames.
    rig.fake.emitState(SttSessionState.connected);
    rig.fake.emitFrame(
      _frame(kind: SttSessionFrameKind.final_, text: 'leaked'),
    );
    await _pump(5);
    expect(rig.controller.state, SttSessionState.unavailable);
    expect(rig.lines, isEmpty);

    // Controller is not stuck in connecting and can start cleanly next time.
    rig.fake.connectError = null;
    expect(await rig.controller.start(), SttSessionState.connected);
    await _pump();
    expect(rig.controller.state, SttSessionState.connected);
  });

  test('connect throwing after stop superseded it stays closed', () async {
    final rig = _Rig();
    rig.addCleanup();
    rig.track();
    rig.fake.connectGate = Completer<void>();
    rig.fake.connectError = StateError('late connect failure');

    final starting = rig.controller.start();
    await _until(() => rig.controller.state == SttSessionState.connecting);
    await rig.controller.stop();
    expect(rig.controller.state, SttSessionState.closed);

    rig.fake.connectGate!.complete();
    expect(await starting, SttSessionState.closed);
    await _pump();
    expect(rig.controller.state, SttSessionState.closed);
    expect(rig.states, isNot(contains(SttSessionState.unavailable)));
  });

  test('stop fail-softs when the mic subscription cancel throws', () async {
    final mic = _FakeMic();
    final rig = _Rig(mic: mic);
    rig.addCleanup(extra: () => mic.chunks.close());

    expect(await rig.startConnected(), SttSessionState.connected);
    mic.cancelError = StateError('mic cancel exploded');

    await rig.controller.stop();
    expect(rig.controller.state, SttSessionState.closed);
    expect(rig.controller.micActive, isFalse);
    expect(mic.cancelled, isTrue);
    expect(rig.fake.closeCalls, 1);
  });

  test('unavailable transition swallows a throwing mic.stop', () async {
    final mic = _FakeMic();
    final rig = _Rig(mic: mic);
    rig.addCleanup(extra: () => mic.chunks.close());

    expect(await rig.startConnected(), SttSessionState.connected);
    expect(rig.controller.micActive, isTrue);
    mic.stopError = StateError('mic stop exploded');
    rig.fake.reason = 'session lost';
    rig.fake.emitState(SttSessionState.unavailable);
    await _pump();

    expect(rig.controller.state, SttSessionState.unavailable);
    expect(rig.controller.unavailableReason, 'session lost');
    expect(mic.stopped, isTrue);
    expect(rig.controller.micActive, isFalse);
  });

  test('stop fail-softs when client close throws', () async {
    final rig = _Rig();
    rig.addCleanup();

    expect(await rig.startConnected(), SttSessionState.connected);
    rig.fake.closeError = StateError('close exploded');

    await rig.controller.stop();
    expect(rig.fake.closeCalls, 1);
    expect(rig.controller.state, SttSessionState.closed);
  });

  test('stop superseded during client close does not emit closed twice',
      () async {
    final rig = _Rig();
    rig.addCleanup();

    expect(await rig.startConnected(), SttSessionState.connected);
    rig.fake.closeGate = Completer<void>();

    final stopping1 = rig.controller.stop();
    await _until(() => rig.fake.closeCalls >= 1);
    final stopping2 = rig.controller.stop();
    await _until(() => rig.fake.closeCalls >= 2);
    rig.fake.closeGate!.complete();
    await stopping1;
    await stopping2;
    await _pump();

    expect(rig.controller.state, SttSessionState.closed);
    expect(
      rig.states.where((s) => s == SttSessionState.closed).length,
      1,
    );
  });

  test('stop superseded during subscription cancel does not re-emit closed',
      () async {
    final rig = _Rig();
    rig.addCleanup();

    expect(await rig.startConnected(), SttSessionState.connected);
    rig.fake.cancelGate = Completer<void>();
    final cancelAtEntry = rig.fake.cancelEntered;

    final stopping1 = rig.controller.stop();
    await _until(() => rig.fake.cancelEntered > cancelAtEntry);
    final stopping2 = rig.controller.stop();
    // Release the gate so the frozen first stop can observe its stale
    // generation once it resumes past _cancelSubs; assert it emits no
    // second closed on top of the one the second stop lands.
    rig.fake.cancelGate!.complete();
    await stopping2;
    await stopping1;
    await _pump();

    expect(rig.controller.state, SttSessionState.closed);
    expect(
      rig.states.where((s) => s == SttSessionState.closed).length,
      1,
    );
  });

  test('stop stays out while a replacement capture owns the mic (L179)',
      () async {
    // L179 fires only when stop() passed its gen checks AND a fresh micSub
    // exists. To enter that window without tripping either gen check, the
    // replacement micSub must appear while _cancelSubs itself is awaited,
    // and the capture must already have been active when stop() began
    // (so micWasActive is true). Hold the client frameSub cancel open,
    // then emit a spontaneous connected (same generation — no start/stop
    // bump) so _startMic installs the replacement sub.
    final mic = _FakeMic();
    final rig = _Rig(mic: mic);
    rig.addCleanup(extra: () => mic.chunks.close());

    expect(await rig.startConnected(), SttSessionState.connected);
    expect(rig.controller.micActive, isTrue);

    rig.fake.cancelGate = Completer<void>();
    final cancelAtEntry = rig.fake.cancelEntered;

    final stopping = rig.controller.stop();
    await _until(() => rig.fake.cancelEntered > cancelAtEntry);
    // stop() is frozen inside _cancelSubs (its first cancel). The mic
    // sub was already released by the earlier awaited _stopMic, so the
    // next spontaneous connected installs a fresh one.
    rig.fake.emitState(SttSessionState.connected);
    await _pump();
    // The fresh capture must be live before we release the gate.
    expect(rig.controller.micActive, isTrue);

    rig.fake.cancelGate!.complete();
    await stopping;
    await _pump();

    // Gen checks passed (no start/stop bump), but the mic-ownership
    // guard must keep this stop from emitting closed over the live
    // replacement capture.
    expect(rig.controller.micActive, isTrue);
    expect(rig.states, isNot(contains(SttSessionState.closed)));
  });

  test('mic chunks drop while not connected and when empty', () async {
    final mic = _FakeMic();
    final rig = _Rig(mic: mic);
    rig.addCleanup(extra: () => mic.chunks.close());

    expect(await rig.startConnected(), SttSessionState.connected);

    rig.fake.emitState(SttSessionState.connecting);
    await _pump();
    mic.chunks.add(_chunk(9000));
    await _pump();
    expect(rig.fake.sent, isEmpty);

    rig.fake.emitState(SttSessionState.connected);
    await _pump();
    mic.chunks.add(
      MicChunk(pcm16Bytes: Uint8List(0), sampleRate: 16000),
    );
    await _pump();
    expect(rig.fake.sent, isEmpty);

    final loud = _chunk(9000);
    mic.chunks.add(loud);
    await _pump();
    expect(rig.fake.sent, hasLength(1));
    expect(rig.fake.sent.single, loud.pcm16Bytes);
    expect(rig.controller.state, SttSessionState.connected);
  });

  test('sendChunk returning false lands in unavailable and clears interim',
      () async {
    final mic = _FakeMic();
    final rig = _Rig(mic: mic);
    rig.addCleanup(extra: () => mic.chunks.close());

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
  });

  test('late sendChunk error after stop is ignored', () async {
    final mic = _FakeMic();
    final rig = _Rig(mic: mic);
    rig.addCleanup(extra: () => mic.chunks.close());

    expect(await rig.startConnected(), SttSessionState.connected);
    rig.fake.sendGate = Completer<void>();
    rig.fake.sendError = StateError('late send error');
    mic.chunks.add(_chunk(9000));
    await _until(() => rig.fake.sendCalls == 1);

    await rig.controller.stop();
    expect(rig.controller.state, SttSessionState.closed);

    rig.fake.sendGate!.complete();
    await _pump();
    expect(rig.controller.state, SttSessionState.closed);
    expect(rig.states, isNot(contains(SttSessionState.unavailable)));
  });

  test('error frame surfaces as error transcript; frames after '
      'unavailable drop', () async {
    final rig = _Rig();
    rig.addCleanup();

    expect(await rig.startConnected(), SttSessionState.connected);
    rig.lines.clear();

    rig.fake.emitFrame(
      _frame(kind: SttSessionFrameKind.interim, text: 'almost'),
    );
    rig.fake.emitFrame(
      _frame(
        kind: SttSessionFrameKind.final_,
        text: '',
        error: 'daemon exploded',
      ),
    );
    await _pump();
    expect(
      rig.lines.map((l) => '${l.kind.name}:${l.text}'),
      <String>['interim:almost', 'error:daemon exploded'],
    );

    // An empty final clears the interim without adding a line.
    rig.fake.emitFrame(
      _frame(kind: SttSessionFrameKind.final_, text: ''),
    );
    await _pump();
    expect(rig.controller.interimText, '');
    expect(rig.lines, hasLength(2));

    rig.fake.emitState(SttSessionState.unavailable);
    await _pump();
    rig.fake.emitFrame(
      _frame(kind: SttSessionFrameKind.interim, text: 'too late'),
    );
    rig.fake.emitFrame(
      _frame(kind: SttSessionFrameKind.final_, text: 'way too late'),
    );
    await _pump();
    expect(rig.lines, hasLength(2));
    expect(rig.controller.interimText, '');
  });

  test('setVadGate swaps the gate and resets buffered pre-roll', () async {
    final mic = _FakeMic();
    final gated = VadGate(entryLevel: 0.5, exitLevel: 0.2);
    final rig = _Rig(mic: mic, vadGate: gated);
    rig.addCleanup(extra: () => mic.chunks.close());

    expect(await rig.startConnected(), SttSessionState.connected);

    // Silence is buffered by the gate, not sent.
    mic.chunks.add(_chunk(0));
    await _pump();
    expect(rig.fake.sent, isEmpty);

    // Swapping to a disabled gate passes silence straight through and
    // the previously buffered frame is not replayed.
    rig.controller.setVadGate(VadGate.disabled());
    mic.chunks.add(_chunk(0));
    await _pump();
    expect(rig.fake.sent, hasLength(1));

    // Re-gating resets pre-roll: buffer a silence frame, swap in a fresh
    // gate, then a loud frame sends only itself.
    rig.controller.setVadGate(VadGate(entryLevel: 0.5, exitLevel: 0.2));
    mic.chunks.add(_chunk(0));
    await _pump();
    rig.controller.setVadGate(VadGate(entryLevel: 0.5, exitLevel: 0.2));
    // 20000 / 32768 ~= 0.61 >= entryLevel 0.5
    final loud = _chunk(20000);
    mic.chunks.add(loud);
    await _pump();
    expect(rig.fake.sent, hasLength(2));
    expect(rig.fake.sent.last, loud.pcm16Bytes);
  });

  test('micUnavailableReason only surfaces through the probe interface',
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
}
