// SPDX-License-Identifier: MIT

// Deterministic unit tests for PiperTtsEngine edge cases. No real piper
// binary or model is required: synthesis runs through an injected fake
// processRunner, and missing-model/binary failures are exercised through
// initialize() before any process is spawned.

import 'dart:io';
import 'dart:typed_data';

import 'package:anima_control/speech/piper_tts_engine.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:flutter_test/flutter_test.dart';

typedef _Runner = Future<PiperProcessResult> Function(
  String executable,
  List<String> arguments,
  String text, {
  String? workingDirectory,
});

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

_Runner _wavRunner({
  int sampleRate = 22050,
  List<int>? samples,
  void Function(List<String> args, String text)? onCall,
}) {
  return (executable, arguments, text, {workingDirectory}) async {
    onCall?.call(arguments, text);
    final out = arguments[arguments.indexOf('--output_file') + 1];
    await File(out).writeAsBytes(
      _wav16(
        sampleRate: sampleRate,
        channels: 1,
        samples: samples ?? const <int>[0, 16384, -16384, 32767],
      ),
    );
    return PiperProcessResult(0, '', stdinText: text);
  };
}

Future<void> _cleanup(Directory d) async {
  if (await d.exists()) await d.delete(recursive: true);
}

Future<File> _modelFile(Directory dir) async =>
    File('${dir.path}${Platform.pathSeparator}voice.onnx')
      ..createSync(recursive: true);

void main() {
  late Directory tempDir;
  late File model;

  setUp(() async {
    tempDir = await Directory.systemTemp.createTemp('anima-nem008-');
    model = await _modelFile(tempDir);
  });

  tearDown(() async => _cleanup(tempDir));

  test('empty executable path fails loudly in initialize (missing binary)',
      () async {
    final engine = PiperTtsEngine(
      executable: '',
      modelPath: model.path,
      processRunner: _wavRunner(),
    );
    await expectLater(
      engine.initialize(),
      throwsA(isA<TtsEngineUnavailable>().having(
        (e) => e.reason,
        'reason',
        contains('executable path is empty'),
      )),
    );
    engine.dispose();
  });

  test('missing model file fails loudly in initialize (missing model)',
      () async {
    final missing =
        '${tempDir.path}${Platform.pathSeparator}no-such-voice.onnx';
    final engine = PiperTtsEngine(
      executable: 'piper',
      modelPath: missing,
      processRunner: _wavRunner(),
    );
    await expectLater(
      engine.initialize(),
      throwsA(isA<TtsEngineUnavailable>().having(
        (e) => e.reason,
        'reason',
        contains(missing),
      )),
    );
    engine.dispose();
  });

  test('empty text is rejected before the runner is touched', () async {
    var runnerCalled = false;
    final engine = PiperTtsEngine(
      executable: 'piper',
      modelPath: model.path,
      processRunner: (e, a, t, {workingDirectory}) async {
        runnerCalled = true;
        return PiperProcessResult(0, '', stdinText: t);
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
    expect(runnerCalled, isFalse);
    engine.dispose();
  });

  test('whitespace-only text is rejected before the runner is touched',
      () async {
    var runnerCalled = false;
    final engine = PiperTtsEngine(
      executable: 'piper',
      modelPath: model.path,
      processRunner: (e, a, t, {workingDirectory}) async {
        runnerCalled = true;
        return PiperProcessResult(0, '', stdinText: t);
      },
    );
    await expectLater(
      engine.synthesizeToSource('   \n\t '),
      throwsA(isA<TtsEngineUnavailable>().having(
        (e) => e.reason,
        'reason',
        'text must not be empty',
      )),
    );
    expect(runnerCalled, isFalse);
    engine.dispose();
  });

  test('nonzero piper exit maps to unavailable with exit code and stderr',
      () async {
    final engine = PiperTtsEngine(
      executable: 'piper',
      modelPath: model.path,
      processRunner: (e, a, t, {workingDirectory}) async =>
          PiperProcessResult(2, 'voice load failed', stdinText: t),
    );
    await expectLater(
      engine.synthesizeToSource('hello'),
      throwsA(isA<TtsEngineUnavailable>().having(
        (e) => e.reason,
        'reason',
        'piper exited 2: voice load failed',
      )),
    );
    engine.dispose();
  });

  test('configuration and lifecycle: explicit args, id, sampleRate, dispose',
      () async {
    final engine = PiperTtsEngine(
      executable: 'custom-piper',
      modelPath: model.path,
      processRunner: _wavRunner(sampleRate: 24000),
    );
    expect(engine.id, 'piper');
    expect(engine.executable, 'custom-piper');
    expect(engine.modelPath, model.path);
    expect(engine.sampleRate, 0);

    await engine.synthesizeToSource('tone');
    expect(engine.sampleRate, 24000);

    engine.dispose();
    expect(engine.sampleRate, 0);
    engine.dispose(); // idempotent
    expect(engine.sampleRate, 0);
  });
}
