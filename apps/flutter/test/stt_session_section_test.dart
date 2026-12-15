// SPDX-License-Identifier: MIT
//
// Speech playground "Live transcribe" section widget tests with fake ports:
// start to connected with mic chunks forwarded, interim/final rendering,
// stop to closed, permission-denied reason, error to unavailable. No
// network, no audio device, no file dialog. Mic forwarding is asserted
// end-to-end (controller + fake mic + FakeChatClient) in the last group,
// including the production-path VAD gate applied from `settings/hearing`
// on each live-transcribe start (mirroring chat dictation).

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/protocol.dart';
import 'package:anima_control/daemon_client/rpc.dart';
import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:anima_control/features/speech/speech_playground_screen.dart';
import 'package:anima_control/features/speech/stt_session_controller.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/record_mic_input.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/fakes.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

/// One 20 ms mono frame at 16 kHz (320 samples) of constant amplitude.
MicChunk _pcmFrame(int amplitude) {
  final data = ByteData(320 * 2);
  for (var i = 0; i < 320; i++) {
    data.setInt16(i * 2, amplitude, Endian.little);
  }
  return MicChunk(pcm16Bytes: data.buffer.asUint8List(), sampleRate: 16000);
}

/// Fake client whose hearing-settings read always fails, so the
/// production-path fail-soft (disabled gate) branch is exercised.
class _ThrowingSettingsClient extends FakeChatClient {
  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    throw StateError('settings read failed');
  }
}

class _FakeStt {
  final StreamController<SttSessionState> states =
      StreamController<SttSessionState>.broadcast();
  final StreamController<SttTranscriptLine> lines =
      StreamController<SttTranscriptLine>.broadcast();
  SttSessionState current = SttSessionState.idle;
  String? reason;
  bool failStart = false;
  bool micActiveNow = false;
  String? micReason;
  String interim = '';
  int startCalls = 0;
  int stopCalls = 0;

  SttSessionPorts get ports => SttSessionPorts(
    start: () async {
      startCalls++;
      if (failStart) {
        current = SttSessionState.unavailable;
        reason = 'stt disabled in test';
      } else {
        current = SttSessionState.connected;
        micActiveNow = micReason == null;
      }
      states.add(current);
      return current;
    },
    stop: () async {
      stopCalls++;
      current = SttSessionState.closed;
      micActiveNow = false;
      states.add(current);
    },
    stateStream: states.stream,
    transcripts: lines.stream,
    unavailableReason: () => reason,
    micActive: () => micActiveNow,
    micUnavailableReason: () => micReason,
    interimText: () => interim,
  );

  void emitInterim(String text) {
    interim = text;
    lines.add(SttTranscriptLine(kind: SttTranscriptKind.interim, text: text));
  }

  void emitFinal(String text) {
    interim = '';
    lines.add(SttTranscriptLine(kind: SttTranscriptKind.finalLine, text: text));
  }

  void emitError(String text) =>
      lines.add(SttTranscriptLine(kind: SttTranscriptKind.error, text: text));

  Future<void> closeStreams() async {
    await states.close();
    await lines.close();
  }
}

SpeechPlaygroundPorts _fakePorts() => SpeechPlaygroundPorts(
  synthesize: ({required providerId, required text, voice}) async =>
      <String, dynamic>{},
  transcribe: (bytes) async => '',
  pickWav: () async => null,
  play: (bytes, {required sampleRate}) async {},
);

Future<void> _scrollToTranscribe(WidgetTester tester) async {
  await tester.drag(find.byType(ListView), const Offset(0, -900));
  await tester.pump();
  await tester.drag(find.byType(ListView), const Offset(0, -900));
  await tester.pump();
  await tester.pump();
}

Widget _hostStt(_FakeStt stt) => MaterialApp(
  home: Scaffold(
    body: SpeechPlaygroundScreen(
      client: FakeChatClient(),
      ports: _fakePorts(),
      sttSession: stt.ports,
    ),
  ),
);

/// [FakeChatClient] with an async handler seam, so controller tests can
/// gate connect/send on a [Completer].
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

RpcReply _sttOk(String action, Map<String, dynamic>? payload) => RpcReply(
  action: action,
  ok: true,
  data: action == 'stt_session.connect'
      ? <String, dynamic>{
          'sessionId': 'stt-minted-9',
          'connected': true,
          'providerId': 'deepgram-transcription',
          'model': 'nova-3',
        }
      : <String, dynamic>{},
);

class _FakeMic implements MicInput, MicReasonProbe {
  final StreamController<MicChunk> chunks =
      StreamController<MicChunk>.broadcast();
  bool started = false;
  bool stopped = false;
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
    stopped = true;
  }
}

void main() {
  testWidgets('start connects, interim+final render, stop closes', (
    tester,
  ) async {
    final stt = _FakeStt();
    addTearDown(stt.closeStreams);
    await tester.pumpWidget(_hostStt(stt));
    await tester.pump();
    await _scrollToTranscribe(tester);

    expect(find.text('Live transcribe'), findsOneWidget);
    expect(find.text('Transcribe state: idle'), findsOneWidget);
    expect(find.text('Start live transcribe'), findsOneWidget);
    expect(find.text('Transcribe mic idle'), findsOneWidget);

    await _scrollToTranscribe(tester);
    await tester.tap(find.text('Start live transcribe'));
    await tester.pump();
    await tester.pump();

    expect(find.text('Transcribe state: connected'), findsOneWidget);
    expect(find.text('Stop live transcribe'), findsOneWidget);
    expect(find.text('Transcribe mic capturing'), findsOneWidget);
    expect(stt.startCalls, 1);

    stt.emitInterim('hel');
    await tester.pump();
    expect(find.byKey(const Key('live-transcribe-interim')), findsOneWidget);
    expect(find.text('hel'), findsOneWidget);

    stt.emitFinal('hello');
    await tester.pump();
    expect(find.byKey(const Key('live-transcribe-interim')), findsNothing);
    expect(find.text('hello'), findsOneWidget);

    await tester.tap(find.text('Stop live transcribe'));
    await tester.pump();
    await tester.pump();

    await _scrollToTranscribe(tester);
    expect(find.text('Transcribe state: closed'), findsOneWidget);
    expect(find.text('Start live transcribe'), findsOneWidget);
    expect(stt.stopCalls, 1);
  });

  testWidgets('final arriving after stop still renders, state closed', (
    tester,
  ) async {
    final stt = _FakeStt();
    addTearDown(stt.closeStreams);
    await tester.pumpWidget(_hostStt(stt));
    await tester.pump();
    await _scrollToTranscribe(tester);
    await tester.tap(find.text('Start live transcribe'));
    await tester.pump();
    await tester.pump();
    stt.emitInterim('hel');
    await tester.pump();
    await tester.tap(find.text('Stop live transcribe'));
    await tester.pump();
    await tester.pump();
    await _scrollToTranscribe(tester);
    expect(find.text('Transcribe state: closed'), findsOneWidget);
    expect(stt.stopCalls, 1);

    stt.emitFinal('late hello');
    await tester.pump();
    expect(find.text('late hello'), findsOneWidget);
    expect(find.byKey(const Key('live-transcribe-interim')), findsNothing);
    expect(find.text('Transcribe state: closed'), findsOneWidget);
  });

  testWidgets('unavailable reason is shown after failed start', (tester) async {
    final stt = _FakeStt()..failStart = true;
    addTearDown(stt.closeStreams);
    await tester.pumpWidget(_hostStt(stt));
    await tester.pump();

    await _scrollToTranscribe(tester);
    await tester.tap(find.text('Start live transcribe'));
    await tester.pump();
    await tester.pump();

    expect(find.text('Transcribe state: unavailable'), findsOneWidget);
    expect(
      find.textContaining('Unavailable: stt disabled in test'),
      findsOneWidget,
    );
  });

  testWidgets('mic permission denied shows the reason, no fake capture', (
    tester,
  ) async {
    final stt = _FakeStt()..micReason = 'Microphone permission denied.';
    addTearDown(stt.closeStreams);
    await tester.pumpWidget(_hostStt(stt));
    await tester.pump();

    await _scrollToTranscribe(tester);
    await tester.tap(find.text('Start live transcribe'));
    await tester.pump();
    await tester.pump();

    expect(find.text('Transcribe state: connected'), findsOneWidget);
    expect(find.byKey(const Key('live-transcribe-mic-state')), findsOneWidget);
    expect(
      find.textContaining(
        'Transcribe mic unavailable: Microphone permission denied.',
      ),
      findsOneWidget,
    );
    expect(find.text('Transcribe mic capturing'), findsNothing);
  });

  testWidgets('error frame surfaces reason without crashing', (tester) async {
    final stt = _FakeStt();
    addTearDown(stt.closeStreams);
    await tester.pumpWidget(_hostStt(stt));
    await tester.pump();

    await _scrollToTranscribe(tester);
    await tester.tap(find.text('Start live transcribe'));
    await tester.pump();
    await tester.pump();

    stt.emitError('provider stream closed');
    await tester.pump();

    expect(
      find.textContaining('Unavailable: provider stream closed'),
      findsOneWidget,
    );
    // Section still renders and can stop cleanly.
    expect(find.text('Live transcribe'), findsOneWidget);
    await tester.tap(find.text('Stop live transcribe'));
    await tester.pump();
    await _scrollToTranscribe(tester);
    expect(find.text('Transcribe state: closed'), findsOneWidget);
  });

  test(
    'controller forwards mic chunks after connected, stop closes session',
    () async {
      final fake = FakeChatClient();
      final sentAudio = <String>[];
      var closeCalls = 0;
      fake.onCall = (action, payload) {
        if (action == 'stt_session.send') {
          sentAudio.add(payload?['audio'] as String);
        }
        if (action == 'stt_session.close') closeCalls++;
        return RpcReply(
          action: action,
          ok: true,
          data: action == 'stt_session.connect'
              ? <String, dynamic>{
                  'sessionId': 'stt-minted-9',
                  'connected': true,
                  'providerId': 'deepgram-transcription',
                  'model': 'nova-3',
                }
              : <String, dynamic>{},
        );
      };
      final mic = _FakeMic();
      final controller = SttSessionController(
        client: SttSessionClient(client: fake),
        mic: mic,
      );
      addTearDown(() async {
        await controller.dispose();
        fake.dispose();
      });

      final lines = <SttTranscriptLine>[];
      final sub = controller.transcripts.listen(lines.add);
      addTearDown(sub.cancel);

      // Mic chunk before connect is never started, let alone forwarded.
      expect(controller.state, SttSessionState.idle);
      expect(await controller.start(), SttSessionState.connected);
      expect(mic.started, isTrue);

      final pcm = Uint8List.fromList(<int>[7, 0, 8, 0]);
      mic.chunks.add(MicChunk(pcm16Bytes: pcm, sampleRate: 16000));
      await _pump();
      await _pump();
      expect(sentAudio, <String>[base64Encode(pcm)]);

      // SessionId-filtered frames route interim/final/error to the UI.
      fake.emitEvent(
        const GatewayEventFrame(
          topic: EventTopic.sttSessionFrame,
          rawTopic: 'stt_session.frame',
          data: <String, dynamic>{
            'sessionId': 'stt-minted-9',
            'kind': 'interim',
            'text': 'wo',
            'seq': 1,
            'ts_ms': 1,
          },
        ),
      );
      fake.emitEvent(
        const GatewayEventFrame(
          topic: EventTopic.sttSessionFrame,
          rawTopic: 'stt_session.frame',
          data: <String, dynamic>{
            'sessionId': 'stt-minted-9',
            'kind': 'final',
            'text': 'words',
            'seq': 2,
            'ts_ms': 2,
          },
        ),
      );
      fake.emitEvent(
        const GatewayEventFrame(
          topic: EventTopic.sttSessionFrame,
          rawTopic: 'stt_session.frame',
          data: <String, dynamic>{
            'sessionId': 'someone-else',
            'kind': 'final',
            'text': 'dropped',
            'seq': 3,
            'ts_ms': 3,
          },
        ),
      );
      await _pump();
      await _pump();

      expect(lines.map((l) => '${l.kind.name}:${l.text}'), <String>[
        'interim:wo',
        'finalLine:words',
      ]);
      expect(controller.interimText, '');

      await controller.stop();
      expect(closeCalls, 1);
      expect(mic.stopped, isTrue);
      expect(controller.state, SttSessionState.closed);
    },
  );

  test('stop during gated connect never starts the mic', () async {
    final fake = _AsyncFakeChatClient();
    final connectGate = Completer<RpcReply>();
    final closedIds = <String>[];
    fake.asyncHandler = (action, payload) async {
      if (action == 'stt_session.connect') return connectGate.future;
      if (action == 'stt_session.close') {
        closedIds.add(payload?['sessionId'] as String);
      }
      return _sttOk(action, payload);
    };
    final mic = _FakeMic();
    final controller = SttSessionController(
      client: SttSessionClient(client: fake),
      mic: mic,
    );
    addTearDown(() async {
      await controller.dispose();
      fake.dispose();
    });

    final starting = controller.start();
    await _pump();
    await controller.stop();
    expect(controller.state, SttSessionState.closed);

    connectGate.complete(_sttOk('stt_session.connect', null));
    expect(await starting, SttSessionState.closed);
    await _pump();
    await _pump();
    expect(mic.started, isFalse);
    expect(controller.state, SttSessionState.closed);
    expect(closedIds, contains('stt-minted-9'));
  });

  test('late send failure after stop and after restart is ignored', () async {
    final fake = _AsyncFakeChatClient();
    final sendGate = Completer<RpcReply>();
    var sends = 0;
    fake.asyncHandler = (action, payload) async {
      if (action == 'stt_session.send' && ++sends == 1) {
        return sendGate.future;
      }
      return _sttOk(action, payload);
    };
    final mic = _FakeMic();
    final controller = SttSessionController(
      client: SttSessionClient(client: fake),
      mic: mic,
    );
    addTearDown(() async {
      await controller.dispose();
      fake.dispose();
    });

    expect(await controller.start(), SttSessionState.connected);
    mic.chunks.add(
      MicChunk(pcm16Bytes: Uint8List.fromList(<int>[7, 0]), sampleRate: 16000),
    );
    await _pump();

    await controller.stop();
    expect(controller.state, SttSessionState.closed);
    sendGate.complete(
      const RpcReply(
        action: 'stt_session.send',
        ok: false,
        error: RpcError(code: 'rpc_error', message: 'late send error'),
      ),
    );
    await _pump();
    await _pump();
    expect(controller.state, SttSessionState.closed);

    // Restart, then fail again from the dead generation's twin: the
    // controller itself must ignore it just like the client does.
    final secondGate = Completer<RpcReply>();
    var secondSends = 0;
    fake.asyncHandler = (action, payload) async {
      if (action == 'stt_session.send' && ++secondSends == 1) {
        return secondGate.future;
      }
      return _sttOk(action, payload);
    };
    expect(await controller.start(), SttSessionState.connected);
    mic.chunks.add(
      MicChunk(pcm16Bytes: Uint8List.fromList(<int>[8, 0]), sampleRate: 16000),
    );
    await _pump();

    // Stop the second session while its send is gated, restart a third,
    // then complete the gated send with an error reply.
    final stopping = controller.stop();
    await _pump();
    final restarting = controller.start();
    await stopping;
    expect(await restarting, SttSessionState.connected);

    secondGate.complete(
      const RpcReply(
        action: 'stt_session.send',
        ok: false,
        error: RpcError(code: 'rpc_error', message: 'late send error 2'),
      ),
    );
    await _pump();
    await _pump();
    expect(controller.state, SttSessionState.connected);
  });

  test('final arriving during held close/unsubscribe delivered once',
      () async {
    final fake = _AsyncFakeChatClient();
    final closeEntered = Completer<void>();
    final closeGate = Completer<RpcReply>();
    final unsubEntered = Completer<void>();
    final unsubGate = Completer<RpcReply>();
    fake.asyncHandler = (action, payload) async {
      if (action == 'stt_session.close') {
        if (!closeEntered.isCompleted) closeEntered.complete();
        return closeGate.future;
      }
      if (action == 'event.unsubscribe') {
        if (!unsubEntered.isCompleted) unsubEntered.complete();
        return unsubGate.future;
      }
      return _sttOk(action, payload);
    };
    final mic = _FakeMic();
    final controller = SttSessionController(
      client: SttSessionClient(client: fake),
      mic: mic,
    );
    addTearDown(() async {
      await controller.dispose();
      fake.dispose();
    });

    expect(await controller.start(), SttSessionState.connected);

    final lines = <SttTranscriptLine>[];
    final sub = controller.transcripts.listen(lines.add);
    addTearDown(sub.cancel);

    void injectFinal(String text, int seq) => fake.emitEvent(
      GatewayEventFrame(
        topic: EventTopic.sttSessionFrame,
        rawTopic: 'stt_session.frame',
        data: <String, dynamic>{
          'sessionId': 'stt-minted-9',
          'kind': 'final',
          'text': text,
          'seq': seq,
          'ts_ms': seq,
        },
      ),
    );

    // Start stop, wait until the close RPC handler has been ENTERED,
    // only then inject the final, then release the close.
    final stopping = controller.stop();
    await closeEntered.future;
    injectFinal('last words', 9);
    await _pump();
    expect(
      lines.map((l) => '${l.kind.name}:${l.text}'),
      <String>['finalLine:last words'],
    );

    // Duplicate of the same final during the held close: dropped.
    injectFinal('last words', 9);
    await _pump();
    expect(
      lines.map((l) => '${l.kind.name}:${l.text}'),
      <String>['finalLine:last words'],
    );

    // Daemon ordering: close reply written, lane events drained after.
    // Release the close, hold the unsubscribe ack, and inject the queued
    // final in that window — it must still be received exactly once.
    closeGate.complete(_sttOk('stt_session.close', null));
    await unsubEntered.future;
    injectFinal('drained words', 10);
    await _pump();
    expect(
      lines.map((l) => '${l.kind.name}:${l.text}'),
      <String>['finalLine:last words', 'finalLine:drained words'],
    );
    // Duplicate during the held unsubscribe ack: dropped.
    injectFinal('drained words', 10);
    await _pump();
    expect(
      lines.map((l) => '${l.kind.name}:${l.text}'),
      <String>['finalLine:last words', 'finalLine:drained words'],
    );

    unsubGate.complete(_sttOk('event.unsubscribe', null));
    await stopping;
    await _pump();
    await _pump();
    expect(controller.state, SttSessionState.closed);
    expect(
      lines.map((l) => '${l.kind.name}:${l.text}'),
      <String>['finalLine:last words', 'finalLine:drained words'],
    );

    // Old delayed frame after close finished: ignored.
    injectFinal('too late', 11);
    await _pump();
    expect(
      lines.map((l) => '${l.kind.name}:${l.text}'),
      <String>['finalLine:last words', 'finalLine:drained words'],
    );

    // Restart: a delayed frame for a superseded session id is ignored
    // (the fake re-mints the same id, so use a distinct stale id).
    expect(await controller.start(), SttSessionState.connected);
    fake.emitEvent(
      const GatewayEventFrame(
        topic: EventTopic.sttSessionFrame,
        rawTopic: 'stt_session.frame',
        data: <String, dynamic>{
          'sessionId': 'stt-minted-old',
          'kind': 'final',
          'text': 'stale session words',
          'seq': 12,
          'ts_ms': 12,
        },
      ),
    );
    await _pump();
    expect(
      lines.map((l) => '${l.kind.name}:${l.text}'),
      <String>['finalLine:last words', 'finalLine:drained words'],
    );
    injectFinal('fresh words', 13);
    await _pump();
    expect(
      lines.map((l) => '${l.kind.name}:${l.text}'),
      <String>[
        'finalLine:last words',
        'finalLine:drained words',
        'finalLine:fresh words',
      ],
    );
  });

  test('Restarted capture ignores stale partial text', () async {
    final fake = _AsyncFakeChatClient();
    var connections = 0;
    fake.asyncHandler = (action, payload) async {
      if (action != 'stt_session.connect') return _sttOk(action, payload);
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'sessionId': 'capture-${++connections}',
          'connected': true,
        },
      );
    };
    final mic = _FakeMic();
    final controller = SttSessionController(
      client: SttSessionClient(client: fake),
      mic: mic,
    );
    addTearDown(() async {
      await controller.dispose();
      fake.dispose();
    });

    void injectInterim(String sessionId, String text, int seq) =>
        fake.emitEvent(
          GatewayEventFrame(
            topic: EventTopic.sttSessionFrame,
            rawTopic: 'stt_session.frame',
            data: <String, dynamic>{
              'sessionId': sessionId,
              'kind': 'interim',
              'text': text,
              'seq': seq,
              'ts_ms': seq,
            },
          ),
        );

    expect(await controller.start(), SttSessionState.connected);
    injectInterim('capture-1', 'old partial', 1);
    await _pump();
    expect(controller.interimText, 'old partial');

    await controller.stop();
    expect(controller.interimText, '');
    expect(await controller.start(), SttSessionState.connected);
    expect(controller.interimText, '');

    final lines = <SttTranscriptLine>[];
    final sub = controller.transcripts.listen(lines.add);
    addTearDown(sub.cancel);

    expect(connections, 2);
    expect(controller.micActive, isTrue);
    injectInterim('capture-1', 'late partial', 2);
    await _pump();
    expect(lines, isEmpty);
    expect(controller.interimText, '');

    injectInterim('capture-2', 'fresh partial', 1);
    await _pump();
    expect(controller.interimText, 'fresh partial');

    // The old session cannot replace a newer provisional transcript.
    injectInterim('capture-1', 'stale partial', 3);
    await _pump();
    expect(controller.interimText, 'fresh partial');
    expect(
      lines.map((l) => '${l.kind.name}:${l.text}'),
      <String>['interim:fresh partial'],
    );
  });

  testWidgets('production start applies hearing VAD gate, silence gated', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final sent = <String>[];
    final settingsSections = <String>[];
    client.onCall = (action, payload) {
      if (action == 'settings.get') {
        settingsSections.add(payload?['section'] as String);
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'settings': <String, dynamic>{
              'vadThreshold': 0.6,
              'detectionMode': 'vad',
            },
          },
        );
      }
      if (action == 'stt_session.send') {
        sent.add(payload?['audio'] as String);
      }
      return RpcReply(
        action: action,
        ok: true,
        data: action == 'stt_session.connect'
            ? <String, dynamic>{
                'sessionId': 'stt-vad-playground-1',
                'connected': true,
              }
            : <String, dynamic>{},
      );
    };
    final mic = _FakeMic();
    addTearDown(() async => mic.chunks.close());
    // No injected sttSession: the production controller (with micInput)
    // is built by the screen, as in navigation_shell.
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SpeechPlaygroundScreen(
            client: client,
            ports: _fakePorts(),
            micInput: mic,
          ),
        ),
      ),
    );
    await tester.pump();
    await _scrollToTranscribe(tester);
    await tester.tap(find.text('Start live transcribe'));
    await tester.pump();
    await tester.pump();
    await tester.pump();

    expect(settingsSections, <String>['hearing']);
    expect(find.text('Transcribe state: connected'), findsOneWidget);
    expect(mic.started, isTrue);

    // Silence below the 0.6-derived entry level (0.06) is gated.
    mic.chunks.add(_pcmFrame(0));
    await tester.pump();
    await tester.pump();
    expect(sent, isEmpty);

    // Speech clears the gate: buffered pre-roll + speech frame forward.
    mic.chunks.add(_pcmFrame(8000));
    await tester.pump();
    await tester.pump();
    expect(sent, hasLength(2));
    expect(sent.last, base64Encode(_pcmFrame(8000).pcm16Bytes));
  });

  testWidgets('settings read failure leaves gate disabled, start proceeds', (
    tester,
  ) async {
    final client = _ThrowingSettingsClient();
    addTearDown(client.dispose);
    final sent = <String>[];
    client.onCall = (action, payload) {
      if (action == 'stt_session.send') {
        sent.add(payload?['audio'] as String);
      }
      return RpcReply(
        action: action,
        ok: true,
        data: action == 'stt_session.connect'
            ? <String, dynamic>{
                'sessionId': 'stt-vad-failsoft-1',
                'connected': true,
              }
            : <String, dynamic>{},
      );
    };
    final mic = _FakeMic();
    addTearDown(() async => mic.chunks.close());
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SpeechPlaygroundScreen(
            client: client,
            ports: _fakePorts(),
            micInput: mic,
          ),
        ),
      ),
    );
    await tester.pump();
    await _scrollToTranscribe(tester);
    await tester.tap(find.text('Start live transcribe'));
    await tester.pump();
    await tester.pump();
    await tester.pump();

    expect(find.text('Transcribe state: connected'), findsOneWidget);
    // Disabled gate passes silence straight through.
    mic.chunks.add(_pcmFrame(0));
    await tester.pump();
    await tester.pump();
    expect(sent, hasLength(1));
  });
}
