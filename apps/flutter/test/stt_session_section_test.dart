// SPDX-License-Identifier: GPL-3.0-or-later
//
// Speech playground "Live transcribe" section widget tests with fake ports:
// start to connected with mic chunks forwarded, interim/final rendering,
// stop to closed, permission-denied reason, error to unavailable. No
// network, no audio device, no file dialog. Mic forwarding is asserted
// end-to-end (controller + fake mic + FakeChatClient) in the last group.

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
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/fakes.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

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
        GatewayEventFrame(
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
        GatewayEventFrame(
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
        GatewayEventFrame(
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
}
