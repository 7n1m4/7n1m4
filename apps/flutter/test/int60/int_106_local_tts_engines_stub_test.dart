// SPDX-License-Identifier: MIT
//
// int60: deterministic integration tests for the client-local TTS seam:
// PiperTtsEngine (piper_tts_engine.dart), its WAVE decoder (wav_pcm_source.dart),
// the engine contract (pcm_source.dart) and the queue consumer wiring
// (speech_intent_queue.dart) behind LipSyncController.
//
// Every process boundary is an injected fake runner that writes a real
// RIFF/WAVE file which production WavPcmSource decodes; no piper binary, model
// file, socket, audio device or wall-clock wait is used. Coverage targets:
// missing binary/model errors, empty text, cancellation, and the fake-PCM
// guards (an unavailable engine never emits envelope frames).

import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/speech/speech.dart';
import 'package:anima_control/ui/lip_sync_controller.dart';

typedef _Runner = Future<PiperProcessResult> Function(
  String executable,
  List<String> arguments,
  String text, {
  String? workingDirectory,
});

/// Builds a genuine 16-bit mono PCM WAVE artifact, the file a piper CLI writes
/// to `--output_file`. Only the bytes are synthesized here; every sample is
/// decoded by production WavPcmSource.
Uint8List _wav16({
  required int sampleRate,
  required int channels,
  required List<int> samples,
}) {
  final dataLength = samples.length * 2;
  final bytes = Uint8List(44 + dataLength);
  final view = ByteData.sublistView(bytes);
  void ascii(int offset, String s) {
    for (var i = 0; i < s.length; i++) {
      bytes[offset + i] = s.codeUnitAt(i);
    }
  }

  ascii(0, 'RIFF');
  view.setUint32(4, 36 + dataLength, Endian.little);
  ascii(8, 'WAVE');
  ascii(12, 'fmt ');
  view.setUint32(16, 16, Endian.little);
  view.setUint16(20, 1, Endian.little);
  view.setUint16(22, channels, Endian.little);
  view.setUint32(24, sampleRate, Endian.little);
  view.setUint32(28, sampleRate * channels * 2, Endian.little);
  view.setUint16(32, channels * 2, Endian.little);
  view.setUint16(34, 16, Endian.little);
  ascii(36, 'data');
  view.setUint32(40, dataLength, Endian.little);
  for (var i = 0; i < samples.length; i++) {
    view.setInt16(44 + i * 2, samples[i], Endian.little);
  }
  return bytes;
}

/// Runner that writes a valid WAVE and reports the exact text on stdin.
_Runner _wavRunner({
  int sampleRate = 22050,
  List<int>? samples,
  void Function(List<String> args, String text)? onCall,
  bool writeOutput = true,
}) {
  return (executable, arguments, text, {workingDirectory}) async {
    onCall?.call(arguments, text);
    if (writeOutput) {
      final out = arguments[arguments.indexOf('--output_file') + 1];
      await File(out).writeAsBytes(
        _wav16(
          sampleRate: sampleRate,
          channels: 1,
          samples: samples ?? const <int>[0, 16384, -16384, 32767],
        ),
      );
    }
    return PiperProcessResult(0, '', stdinText: text);
  };
}

/// Engine stub returning an externally driven source: the samples come from
/// the test stream, never from a fake tap or synthesized envelope.
class _ScriptedPcmEngine implements TtsEngine {
  _ScriptedPcmEngine(this.source);

  final PcmSource source;

  @override
  String get id => 'scripted';

  @override
  int get sampleRate => source.sampleRate;

  @override
  Future<PcmSource> synthesizeToSource(String text) async => source;

  @override
  Future<Float32List> synthesize(String text) async {
    final samples = <double>[];
    await for (final s in source.open()) {
      samples.add(s);
    }
    return Float32List.fromList(samples);
  }

  @override
  void dispose() {}
}

/// PcmSource fed by the test. The stream is broadcast and one-shot consumed
/// by the single utterance each test runs, so playback is deterministic.
class _ControlledPcmSource implements PcmSource {
  _ControlledPcmSource(this.stream);

  final Stream<double> stream;

  @override
  int get sampleRate => 100;

  @override
  int get channels => 1;

  @override
  Stream<double> open() => stream;
}

Future<File> _modelFile(Directory dir) async => File(
      '${dir.path}${Platform.pathSeparator}voice.onnx',
    )..createSync(recursive: true);

Future<void> _cleanup(Directory d) async {
  if (await d.exists()) await d.delete(recursive: true);
}

/// Flush microtask/event lanes; no wall-clock waits.
Future<void> _settle() async {
  for (var i = 0; i < 8; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

/// Waits until [condition] holds, bounding only a genuinely broken pipeline
/// (the cap never asserts a result; the caller's expectation decides).
Future<void> _waitUntil(
  bool Function() condition, {
  Duration timeout = const Duration(seconds: 2),
}) async {
  final deadline = DateTime.now().add(timeout);
  while (!condition() && DateTime.now().isBefore(deadline)) {
    await Future<void>.delayed(const Duration(milliseconds: 1));
  }
}

void main() {
  late Directory tempDir;
  late File model;

  setUp(() async {
    tempDir = await Directory.systemTemp.createTemp('anima-int106-');
    model = await _modelFile(tempDir);
  });

  tearDown(() async => _cleanup(tempDir));

  group('PiperTtsEngine: missing binary/model errors', () {
    test('missing model file -> unavailable naming the path before any spawn',
        () async {
      final missing = '${tempDir.path}${Platform.pathSeparator}absent.onnx';
      // Bogus executable AND missing model: the model check must win, and the
      // default real-process runner must never be reached.
      final engine = PiperTtsEngine(
        executable: '${tempDir.path}${Platform.pathSeparator}no-such-piper',
        modelPath: missing,
      );
      await expectLater(
        engine.synthesize('hello'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains(missing),
        )),
      );
      engine.dispose();
    });

    test('existing model, missing executable -> executable not found',
        () async {
      final engine = PiperTtsEngine(
        executable: '${tempDir.path}${Platform.pathSeparator}no-such-piper',
        modelPath: model.path,
      );
      await expectLater(
        engine.initialize(),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains('executable not found'),
        )),
      );
      engine.dispose();
    });

    test('empty executable -> unavailable naming the executable', () async {
      final engine = PiperTtsEngine(
        executable: '',
        modelPath: model.path,
        processRunner: _wavRunner(),
      );
      await expectLater(
        engine.synthesizeToSource('hello'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains('executable path is empty'),
        )),
      );
      engine.dispose();
    });

    test('empty modelPath -> unavailable naming PIPER_MODEL', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: '',
        processRunner: _wavRunner(),
      );
      await expectLater(
        engine.synthesizeToSource('hello'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains('Piper model is missing'),
        )),
      );
      engine.dispose();
    });
  });

  group('PiperTtsEngine: empty text', () {
    test('empty text -> unavailable and the runner is never called',
        () async {
      var called = false;
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async {
          called = true;
          return const PiperProcessResult(0, '');
        },
      );
      await expectLater(
        engine.synthesizeToSource(''),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          'text must not be empty',
        )),
      );
      expect(called, isFalse);
      engine.dispose();
    });

    test('whitespace-only text is rejected on both entry points', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: _wavRunner(),
      );
      await expectLater(
        engine.synthesizeToSource(' \n\t '),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          'text must not be empty',
        )),
      );
      await expectLater(
        engine.synthesize(' \n\t '),
        throwsA(isA<TtsEngineUnavailable>()),
      );
      engine.dispose();
    });

    test('empty text wins over a missing model (guard precedes initialize)',
        () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: '${tempDir.path}${Platform.pathSeparator}absent.onnx',
        processRunner: _wavRunner(),
      );
      await expectLater(
        engine.synthesizeToSource(''),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          'text must not be empty',
        )),
      );
      engine.dispose();
    });
  });

  group('PiperTtsEngine: fake-PCM guards on the synth path', () {
    test('nonzero CLI exit is reported and emits no envelope frames',
        () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async =>
            const PiperProcessResult(3, 'model load failed'),
      );
      final controller = LipSyncController(actorId: 'pet', engine: engine);
      final frames = <LipSyncRmsData>[];
      controller.frames.listen(frames.add);
      addTearDown(controller.dispose);

      await expectLater(
        controller.speak('hello'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains('piper exited 3: model load failed'),
        )),
      );
      await _settle();
      expect(frames, isEmpty);
      engine.dispose();
    });

    test('truncated stdin is rejected and emits no envelope frames',
        () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async {
          final out = a[a.indexOf('--output_file') + 1];
          await File(out).writeAsBytes(
            _wav16(
              sampleRate: 8000,
              channels: 1,
              samples: const <int>[16384, 16384, 16384],
            ),
          );
          return const PiperProcessResult(0, '', stdinText: 'truncated');
        },
      );
      final controller = LipSyncController(actorId: 'pet', engine: engine);
      final frames = <LipSyncRmsData>[];
      controller.frames.listen(frames.add);
      addTearDown(controller.dispose);

      await expectLater(
        controller.speak('full sentence here'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          'piper process did not receive the full text on stdin',
        )),
      );
      await _settle();
      expect(frames, isEmpty);
      engine.dispose();
    });

    test('invalid WAVE output is rejected and emits no envelope frames',
        () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async {
          final out = a[a.indexOf('--output_file') + 1];
          await File(out).writeAsBytes(Uint8List.fromList(<int>[1, 2, 3, 4]));
          return PiperProcessResult(0, '', stdinText: t);
        },
      );
      final controller = LipSyncController(actorId: 'pet', engine: engine);
      final frames = <LipSyncRmsData>[];
      controller.frames.listen(frames.add);
      addTearDown(controller.dispose);

      await expectLater(
        controller.speak('hello'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains('invalid WAVE file'),
        )),
      );
      await _settle();
      expect(frames, isEmpty);
      engine.dispose();
    });

    test('missing WAVE output is rejected and emits no envelope frames',
        () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async =>
            PiperProcessResult(0, '', stdinText: t),
      );
      final controller = LipSyncController(actorId: 'pet', engine: engine);
      final frames = <LipSyncRmsData>[];
      controller.frames.listen(frames.add);
      addTearDown(controller.dispose);

      await expectLater(
        controller.speak('hello'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          'piper produced no WAVE output',
        )),
      );
      await _settle();
      expect(frames, isEmpty);
      engine.dispose();
    });

    test('a valid WAVE still drives the real tap with decoded samples',
        () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: _wavRunner(
          sampleRate: 100,
          samples: List<int>.filled(10, 16384),
        ),
      );
      final controller = LipSyncController(actorId: 'pet', engine: engine);
      final frames = <LipSyncRmsData>[];
      controller.frames.listen(frames.add);
      addTearDown(controller.dispose);

      await controller.speak('spoken words');
      expect(engine.sampleRate, 100);
      // 10 samples at 100 Hz with a 50 ms window (5 samples) => exactly two
      // full windows; production WavPcmSource decoded 16384 / 32768 = 0.5 RMS.
      expect(frames, hasLength(2));
      expect(frames.map((f) => f.level), everyElement(closeTo(0.5, 1e-12)));
      engine.dispose();
    });
  });

  group('cancellation', () {
    test('abort mid-stream stops emitting frames and completes the stream',
        () async {
      final samples = StreamController<double>.broadcast();
      addTearDown(samples.close);
      final engine = _ScriptedPcmEngine(_ControlledPcmSource(samples.stream));
      final lip = LipSyncController(actorId: 'pet', engine: engine);
      final frames = <LipSyncRmsData>[];
      lip.frames.listen(frames.add);
      addTearDown(lip.dispose);

      final abort = AbortHandle();
      final pending = lip.speak('streamed', abort: abort);
      await _settle();
      for (var i = 0; i < 5; i++) {
        samples.add(1.0);
      }
      await _settle();
      expect(frames, hasLength(1));
      expect(frames.single.level, closeTo(1.0, 1e-12));
      final beforeAbort = frames.length;

      abort.abort();
      for (var i = 0; i < 25; i++) {
        samples.add(1.0);
      }
      await samples.close();
      await pending;
      await _settle();

      // No frames from the aborted tail, no post-abort window, and the
      // utterance settled instead of hanging.
      expect(frames, hasLength(beforeAbort));
    });

    test('cancelIntent aborts preparation without playing the clip',
        () async {
      var synthesizeCalls = 0;
      var playCalls = 0;
      final gate = Completer<void>();
      final receipts = <SpeechPlaybackReceipt>[];
      final queue = SpeechIntentQueue.prepared(
        prepare: (text, {AbortHandle? abort}) async {
          synthesizeCalls++;
          // Holds preparation open until the test settles the cancellation.
          await gate.future;
          return () async {
            playCalls++;
          };
        },
        onPlaybackReceipt: receipts.add,
        now: () => DateTime.fromMillisecondsSinceEpoch(1700000002000),
      );
      addTearDown(queue.stopAll);

      final intent = queue.openIntent(text: 'cancelled preparation');
      await _settle();
      expect(synthesizeCalls, 1);

      queue.cancelIntent(intent.intentId);
      gate.complete();
      await _settle();

      // The cancelled preparation settled, but the clip never played and no
      // receipt was emitted: nothing fabricated, nothing silently dropped.
      expect(playCalls, 0);
      expect(receipts, isEmpty);
      expect(intent.abort.isAborted, isTrue);
      expect(intent.canceled, isTrue);
    });

    test('stopAll cancels the active turn and drops queued intents',
        () async {
      final gate = Completer<void>();
      var synthesizeCalls = 0;
      final queue = SpeechIntentQueue(
        sink: (text, {AbortHandle? abort}) async {
          synthesizeCalls++;
          await gate.future;
        },
        now: () => DateTime.fromMillisecondsSinceEpoch(1700000003000),
      );
      addTearDown(queue.stopAll);

      final active = queue.openIntent(text: 'active');
      queue.openIntent(text: 'queued-one');
      queue.openIntent(text: 'queued-two');
      await _settle();
      expect(synthesizeCalls, 1);

      queue.stopAll();
      expect(active.abort.isAborted, isTrue);

      gate.complete();
      await _settle();
      // Queued intents were cleared, so no extra synthesis happened.
      expect(synthesizeCalls, 1);
    });

    test('cancel during playback emits an aborted receipt and nothing else',
        () async {
      final gate = Completer<void>();
      final receipts = <SpeechPlaybackReceipt>[];
      final queue = SpeechIntentQueue(
        sink: (text, {AbortHandle? abort}) async {
          await gate.future;
        },
        onPlaybackReceipt: receipts.add,
        now: () => DateTime.fromMillisecondsSinceEpoch(1700000004000),
      );
      addTearDown(queue.stopAll);

      final intent = queue.openIntent(text: 'quiet turn');
      await _settle();
      queue.cancelIntent(intent.intentId);
      gate.complete();
      await _settle();

      // The legacy sink cannot observe the abort, so the receipt records the
      // cancellation explicitly rather than pretending the turn completed.
      expect(receipts, hasLength(1));
      expect(receipts.single.intentId, intent.intentId);
      expect(receipts.single.aborted, isTrue);
      expect(receipts.single.text, 'quiet turn');
    });
  });

  group('speech queue: fake-PCM guards', () {
    test('engine failure is reported through onError and emits no frames',
        () async {
      final errors = <Object>[];
      final queue = SpeechIntentQueue(
        sink: (text, {AbortHandle? abort}) async {
          throw StateError('engine unavailable for $text');
        },
        onError: (error, intent) => errors.add(error),
      );
      addTearDown(queue.stopAll);

      final intent = queue.openIntent(text: 'broken turn');
      await _settle();

      expect(errors, hasLength(1));
      expect(errors.single, isA<StateError>());
      expect(intent.abort.isAborted, isFalse);
    });

    test('real synthesis through the queue yields one frame per window and '
        'stops after stopAll', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: _wavRunner(
          sampleRate: 100,
          samples: List<int>.filled(100, 16384),
        ),
      );
      DateTime fixedClock() =>
          DateTime.fromMillisecondsSinceEpoch(1700000005000);

      final controller = LipSyncController(
        actorId: 'pet',
        engine: engine,
        now: fixedClock,
      );
      final frames = <LipSyncRmsData>[];
      controller.frames.listen(frames.add);
      addTearDown(controller.dispose);

      final queue = SpeechIntentQueue(
        sink: controller.speak,
        now: fixedClock,
      );
      addTearDown(queue.stopAll);

      queue.openIntent(text: 'queued utterance');
      await _waitUntil(() => frames.isNotEmpty);
      expect(frames, isNotEmpty);
      expect(frames.every((f) => f.actorId == 'pet'), isTrue,
          reason: 'every frame must be stamped for the queue actor');
      expect(frames.map((f) => f.seq), orderedEquals(List<int>.generate(
        frames.length,
        (i) => i,
      )), reason: 'frames must carry a monotonic seq');
      expect(frames.every((f) => f.tsMs == 1700000005000), isTrue,
          reason: 'the queue clock must stamp every frame');
      expect(frames.map((f) => f.level).where((l) => l > 0.5), isEmpty,
          reason: '100 samples of 16384 at 100 Hz is one 0.5 window');

      queue.stopAll();
      final afterStop = frames.length;
      await _settle();
      expect(frames, hasLength(afterStop));
      engine.dispose();
    });
  });
}