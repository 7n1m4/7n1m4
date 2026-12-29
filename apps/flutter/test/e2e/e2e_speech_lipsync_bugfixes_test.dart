// SPDX-License-Identifier: MIT
//
// Regression suite for speech, lip-sync, and dictation:
// - P1-1: SpeechIntentQueue duplicate-ID orphan & hung-sink abort race
// - P1-2: LipSyncController/LipSyncGenerator zero-RMS reset frame on stop &
//         monotonic seq across consecutive utterances
// - P1-12: capture cancellation and isolation between dictation takes

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:anima_control/features/speech/dictation_controller.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/speech.dart';
import 'package:anima_control/ui/lip_sync_controller.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/mock_daemon_server.dart';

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

MicChunk _pcmChunk(int amplitude, {int tag = 0}) {
  final data = ByteData(320 * 2);
  for (var i = 0; i < 320; i++) {
    data.setInt16(i * 2, amplitude, Endian.little);
  }
  final bytes = data.buffer.asUint8List();
  if (tag != 0) bytes[0] = tag;
  return MicChunk(pcm16Bytes: bytes, sampleRate: 16000);
}

/// Keeps the device open during cancellation to simulate a final hardware flush.
class _GatedCancelMic implements MicInput {
  Completer<void>? cancelGate;
  bool cancelEntered = false;
  late StreamController<MicChunk> _input;

  @override
  Stream<MicChunk> start() {
    cancelEntered = false;
    _input = StreamController<MicChunk>(
      sync: true,
      onCancel: () async {
        cancelEntered = true;
        await cancelGate?.future;
      },
    );
    return _input.stream;
  }

  void emit(MicChunk chunk) => _input.add(chunk);

  @override
  Future<void> stop() async {
    final input = _input;
    await cancelGate?.future;
    await input.close();
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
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

  group('P1-12 Dictation cancellation', () {
    late _GatedCancelMic mic;
    late DictationController controller;
    late Iterable<RecordedRpcCall> submissions;
    late List<String> transcripts;

    setUp(() async {
      final env = await createConnectedMockClient();
      addTearDown(env.server.dispose);
      addTearDown(env.client.dispose);
      await env.client.settingsSet('audio-device', <String, dynamic>{
        'inputEnabled': true,
        'selectedInputDevice': '',
      });
      await env.client.settingsSet('hearing', <String, dynamic>{
        'activeProvider': 'whisper-local',
        'vadThreshold': 0.6,
      });
      await _pump(1); // Deliver the save invalidation before requesting consent.
      mic = _GatedCancelMic();
      transcripts = <String>[];
      submissions = env.server.recordedCalls.where((c) => c.action == 'stt.transcribe');
      controller = DictationController(client: env.client, mic: mic, onChanged: () {});
      addTearDown(controller.dispose);
      await controller.request(transcripts.add);
      controller.allow();
    });

    test(
      'ignores late microphone chunks while Finish awaits capture release',
      () async {
        final first = _pcmChunk(9000);
        mic.emit(first);
        expect(controller.recording, isTrue);
        final release = mic.cancelGate = Completer<void>();
        final finishing = controller.finish();
        try {
          expect(mic.cancelEntered, isTrue);
          mic.emit(_pcmChunk(9000, tag: 1));
          mic.emit(_pcmChunk(9000, tag: 2));
          await _pump(1);
          expect(submissions, isEmpty);
        } finally {
          release.complete();
        }
        await finishing;
        expect(submissions.single.payload['audio'], base64Encode(first.pcm16Bytes));
        expect(transcripts, <String>['mock transcript']);
        expect(controller.phase, DictationPhase.idle);
      },
    );

    test(
      'discards buffered VAD audio before a new recording',
      () async {
        mic.emit(_pcmChunk(0, tag: 1));
        mic.emit(_pcmChunk(0, tag: 2));
        mic.emit(_pcmChunk(9000, tag: 3));
        expect(controller.recording, isTrue);
        controller.cancel();
        await controller.request(transcripts.add);
        expect(controller.phase, DictationPhase.consent);
        expect(submissions, isEmpty);
        expect(transcripts, isEmpty);

        controller.allow();
        final preRoll = _pcmChunk(0, tag: 4);
        final speech = _pcmChunk(9000, tag: 5);
        mic.emit(preRoll);
        mic.emit(speech);
        await controller.finish();
        expect(
          base64Decode(submissions.single.payload['audio'] as String),
          <int>[...preRoll.pcm16Bytes, ...speech.pcm16Bytes],
        );
        expect(transcripts, <String>['mock transcript']);
        expect(controller.phase, DictationPhase.idle);
      },
    );
  });
}
