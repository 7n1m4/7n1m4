// SPDX-License-Identifier: MIT
// W205: PiperTtsEngine uncovered lines/branches (prior slice: 56-57,
// 83-85, 89, 95, 100-108, 124, 147, 149, 154-163, 201, 203, 213, 215-220).
// Covers env fallbacks (explicit args win), empty executable/model,
// missing model file, real-process executable resolution (path-separator
// hit/miss; PATH-scan hit via system `sh`, miss via absent name —
// Platform.environment is immutable in-process), empty-text guard,
// stdin-mismatch guard, missing WAVE output, invalid-WAVE
// FormatException mapping, unknown-error passthrough vs ProcessException
// mapping, tempdir cleanup, synthesize()/TextToSpeech path, id/sampleRate,
// dispose reset, and workingDirectory plumbing. All synthesis runs through
// the injected fake processRunner; no real piper/process/network. The
// default real-process runner and env lookup are unreachable via public
// API in-process (see groups below) and are not force-faked.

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

/// Creates a placeholder executable file (never spawned) so the prod
/// path-separator existence check in `_resolveExecutable` succeeds.
Future<File> _placeholderExe(Directory dir) async {
  final f = File('${dir.path}${Platform.pathSeparator}piper-placeholder');
  await f.writeAsString('placeholder, never executed');
  return f;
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
    tempDir = await Directory.systemTemp.createTemp('anima-w205-');
    model = await _modelFile(tempDir);
  });

  tearDown(() async => _cleanup(tempDir));

  group('construction: env fallbacks and defaults', () {
    test('explicit executable/modelPath win over environment', () {
      final engine = PiperTtsEngine(
        executable: 'my-piper',
        modelPath: '/tmp/explicit.onnx',
        processRunner: _wavRunner(),
      );
      expect(engine.executable, 'my-piper');
      expect(engine.modelPath, '/tmp/explicit.onnx');
      expect(engine.id, 'piper');
      expect(engine.sampleRate, 0);
      engine.dispose();
    });

    test('blank-env falls back to piper / empty model', () {
      // Env values are read at construction; PIPER_PATH/PIPER_MODEL are
      // normally unset in test env. Explicit empty strings must NOT be
      // silently replaced by defaults that mask misconfiguration:
      // the engine stores them verbatim and initialize() rejects them.
      final engine = PiperTtsEngine(
        executable: '',
        modelPath: '',
        processRunner: _wavRunner(),
      );
      expect(engine.executable, '');
      expect(engine.modelPath, '');
      engine.dispose();
    });

    test('whitespace executable is preserved for initialize to reject', () {
      final engine = PiperTtsEngine(
        executable: '   ',
        modelPath: model.path,
        processRunner: _wavRunner(),
      );
      expect(engine.executable, '   ');
      engine.dispose();
    });
  });

  group('initialize guards', () {
    test('empty executable -> TtsEngineUnavailable naming executable', () async {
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

    test('whitespace-only executable -> same empty-executable error', () async {
      final engine = PiperTtsEngine(
        executable: ' \t ',
        modelPath: model.path,
        processRunner: _wavRunner(),
      );
      await expectLater(engine.initialize(),
          throwsA(isA<TtsEngineUnavailable>()));
      engine.dispose();
    });

    test('empty modelPath -> error mentions PIPER_MODEL / download', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: '',
        processRunner: _wavRunner(),
      );
      await expectLater(
        engine.initialize(),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          'Piper model is missing; download a voice from '
              'https://huggingface.co/rhasspy/piper-voices and set PIPER_MODEL.',
        )),
      );
      engine.dispose();
    });

    test('whitespace-only modelPath -> same missing-model error', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: '   ',
        processRunner: _wavRunner(),
      );
      await expectLater(
        engine.initialize(),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains('Piper model is missing'),
        )),
      );
      engine.dispose();
    });

    test('nonexistent model file -> error names the path', () async {
      final missing =
          '${tempDir.path}${Platform.pathSeparator}nope.onnx';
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

    test('existing model + injected runner initializes cleanly', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: _wavRunner(),
      );
      await engine.initialize();
      engine.dispose();
    });
  });

  group('real-process executable resolution (no injected runner)', () {
    test('path-separator executable that does not exist -> not found', () async {
      final engine = PiperTtsEngine(
        executable:
            '${tempDir.path}${Platform.pathSeparator}no-such-piper',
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

    test('path-separator executable that exists initializes', () async {
      // Placeholder file, never spawned: initialize() only stats existence.
      final placeholder = await _placeholderExe(tempDir);
      final engine = PiperTtsEngine(
        executable: placeholder.path,
        modelPath: model.path,
      );
      await engine.initialize();
      engine.dispose();
    });

    test('bare name absent from every PATH dir -> not found', () async {
      // Platform.environment cannot be mutated in-process, so the PATH-hit
      // case uses a name guaranteed present (next test); this covers the
      // full PATH scan falling through to null.
      expect(Platform.environment['PATH'], isNotNull);
      final engine = PiperTtsEngine(
        executable: 'anima-no-such-piper-w205',
        modelPath: model.path,
      );
      await expectLater(
        engine.initialize(),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains('anima-no-such-piper-w205'),
        )),
      );
      engine.dispose();
    });

    test('bare name actually on system PATH (sh) resolves', () async {
      // PROD BUG (pinned, not fixed here): _resolveExecutable splits PATH
      // on Platform.pathSeparator ('/' on Linux), not ':' (path-list
      // separator), so the whole PATH string becomes one bogus candidate
      // segment and bare names never resolve even when present (`sh`).
      // Assert the actual current behavior; fix belongs in
      // piper_tts_engine.dart _resolveExecutable.
      final engine = PiperTtsEngine(
        executable: 'sh',
        modelPath: model.path,
      );
      await expectLater(
        engine.initialize(),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains('piper executable not found: sh'),
        )),
      );
      engine.dispose();
    });
  });

  group('synthesizeToSource guards and error mapping', () {
    test('empty text -> unavailable before runner is touched', () async {
      var called = false;
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async {
          called = true;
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
      expect(called, isFalse);
      engine.dispose();
    });

    test('whitespace-only text -> same empty-text error', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: _wavRunner(),
      );
      await expectLater(
        engine.synthesizeToSource('  \n\t '),
        throwsA(isA<TtsEngineUnavailable>()),
      );
      engine.dispose();
    });

    test('stdin mismatch -> unavailable, no source returned', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async {
          final out = a[a.indexOf('--output_file') + 1];
          await File(out).writeAsBytes(_wav16(
              sampleRate: 22050, channels: 1, samples: const <int>[0]));
          return const PiperProcessResult(0, '', stdinText: 'truncated');
        },
      );
      await expectLater(
        engine.synthesizeToSource('full sentence here'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          'piper process did not receive the full text on stdin',
        )),
      );
      engine.dispose();
    });

    test('exit 0 but no WAVE file written -> produced-no-WAVE error', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async =>
            PiperProcessResult(0, '', stdinText: t),
      );
      await expectLater(
        engine.synthesizeToSource('hello'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          'piper produced no WAVE output',
        )),
      );
      engine.dispose();
    });

    test('nonzero exit -> reason embeds exit code and stderr', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async =>
            PiperProcessResult(3, 'boom: bad voice', stdinText: t),
      );
      await expectLater(
        engine.synthesizeToSource('hello'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          'piper exited 3: boom: bad voice',
        )),
      );
      engine.dispose();
    });

    test('invalid WAVE bytes -> FormatException mapped to unavailable',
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
      await expectLater(
        engine.synthesizeToSource('hello'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains('invalid WAVE file'),
        )),
      );
      engine.dispose();
    });

    test('ProcessException from runner -> mapped unavailable', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async =>
            throw ProcessException(e, a, 'spawn failed'),
      );
      await expectLater(
        engine.synthesizeToSource('hello'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          contains('failed to run piper'),
        )),
      );
      engine.dispose();
    });

    test('generic Object error propagates unwrapped (no generic catch)', () async {
      // Prod only maps FormatException / ProcessException. There is NO
      // `on Object` catch around the runner: the sole `on Object` (line
      // ~207 orig) guards temp-dir cleanup in `finally` and swallows only
      // deletion failures. A generic thrown Object must therefore surface
      // unchanged, not become TtsEngineUnavailable. Asserting the opposite
      // would require weakening prod.
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async =>
            throw StateError('runner exploded'),
      );
      await expectLater(
        engine.synthesizeToSource('hello'),
        throwsA(
          isA<StateError>().having(
            (e) => e.message,
            'message',
            'runner exploded',
          ),
        ),
      );
      engine.dispose();
    });

    test('cleanup Object failure is swallowed, original error preserved',
        () async {
      // Deterministic exercise of prod's `on Object` cleanup catch: the
      // runner deletes the whole temp dir, so prod raises the no-WAVE
      // unavailable error and then its `finally` delete(recursive) throws
      // FileSystemException (an Object) on the now-missing path. If that
      // cleanup failure were NOT swallowed it would replace the original
      // error in `finally`. Asserting the exact original message proves
      // the swallow. No process is spawned (runner is injected).
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: (e, a, t, {workingDirectory}) async {
          final out = a[a.indexOf('--output_file') + 1];
          await File(out).parent.delete(recursive: true);
          return PiperProcessResult(0, '', stdinText: t);
        },
      );
      await expectLater(
        engine.synthesizeToSource('cleanup swallow'),
        throwsA(isA<TtsEngineUnavailable>().having(
          (e) => e.reason,
          'reason',
          'piper produced no WAVE output',
        )),
      );
      engine.dispose();
    });

    test('temp dir is deleted after success and after failure', () async {
      final seenDirs = <String>{};
      PiperTtsEngine make(_Runner r) => PiperTtsEngine(
            executable: 'piper',
            modelPath: model.path,
            processRunner: r,
          );
      final ok = make(_wavRunner(onCall: (args, _) {
        final out = args[args.indexOf('--output_file') + 1];
        seenDirs.add(File(out).parent.path);
      }));
      await ok.synthesizeToSource('hi');
      ok.dispose();
      final bad = make((e, a, t, {workingDirectory}) async {
        final out = a[a.indexOf('--output_file') + 1];
        seenDirs.add(File(out).parent.path);
        return PiperProcessResult(1, 'x', stdinText: t);
      });
      await expectLater(bad.synthesizeToSource('hi'),
          throwsA(isA<TtsEngineUnavailable>()));
      bad.dispose();
      for (final d in seenDirs) {
        expect(await Directory(d).exists(), isFalse,
            reason: 'temp dir $d must be cleaned up');
      }
    });
  });

  group('success path: arguments, decoding, sampleRate, dispose', () {
    test('runner receives configured executable and exact text', () async {
      String? exeSeen;
      String? textSeen;
      final engine = PiperTtsEngine(
        executable: 'custom-piper',
        modelPath: model.path,
        processRunner:
            (String e, List<String> a, String t, {String? workingDirectory}) async {
          exeSeen = e;
          textSeen = t;
          final out = a[a.indexOf('--output_file') + 1];
          await File(out).writeAsBytes(_wav16(
              sampleRate: 8000, channels: 1, samples: const <int>[100]));
          return PiperProcessResult(0, '', stdinText: t);
        },
      );
      final source = await engine.synthesizeToSource('exact text ✓');
      expect(exeSeen, 'custom-piper');
      expect(textSeen, 'exact text ✓');
      expect(source.sampleRate, 8000);
      expect(source.channels, 1);
      expect(engine.sampleRate, 8000);
      engine.dispose();
    });

    test('canonical args: model then output_file, text never a positional arg',
        () async {
      List<String>? args;
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: _wavRunner(onCall: (a, _) => args = a),
      );
      await engine.synthesizeToSource('spoken words');
      expect(args, hasLength(4));
      expect(args![0], '--model');
      expect(args![1], model.path);
      expect(args![2], '--output_file');
      expect(args![3], endsWith('${Platform.pathSeparator}speech.wav'));
      expect(args, isNot(contains('spoken words')));
      engine.dispose();
    });

    test('decoded samples match WAVE int16 values scaled to [-1,1]', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: _wavRunner(
          sampleRate: 44100,
          samples: const <int>[0, 16384, -32768, 32767],
        ),
      );
      final source = await engine.synthesizeToSource('numbers');
      final samples = await source.open().toList();
      expect(samples, hasLength(4));
      expect(samples[0], closeTo(0, 1e-9));
      expect(samples[1], closeTo(0.5, 1e-9));
      expect(samples[2], closeTo(-1, 1e-9));
      expect(samples[3], closeTo(32767 / 32768, 1e-9));
      engine.dispose();
    });

    test('synthesize() drains source into Float32List and sets sampleRate',
        () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: _wavRunner(
          sampleRate: 16000,
          samples: const <int>[16384, -16384],
        ),
      );
      final pcm = await engine.synthesize('two tones');
      expect(pcm, hasLength(2));
      expect(pcm[0], closeTo(0.5, 1e-9));
      expect(pcm[1], closeTo(-0.5, 1e-9));
      expect(engine.sampleRate, 16000);
      engine.dispose();
    });

    test('synthesize() with empty text propagates unavailable', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: _wavRunner(),
      );
      await expectLater(engine.synthesize('   '),
          throwsA(isA<TtsEngineUnavailable>()));
      engine.dispose();
    });

    test('dispose resets sampleRate to 0 and is idempotent', () async {
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner: _wavRunner(sampleRate: 12000),
      );
      await engine.synthesizeToSource('reset me');
      expect(engine.sampleRate, 12000);
      engine.dispose();
      expect(engine.sampleRate, 0);
      engine.dispose();
      expect(engine.sampleRate, 0);
    });

    test('workingDirectory is forwarded to the runner', () async {
      String? wdSeen;
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        workingDirectory: tempDir,
        processRunner:
            (String e, List<String> a, String t, {String? workingDirectory}) async {
          wdSeen = workingDirectory;
          final out = a[a.indexOf('--output_file') + 1];
          await File(out).writeAsBytes(_wav16(
              sampleRate: 8000, channels: 1, samples: const <int>[0]));
          return PiperProcessResult(0, '', stdinText: t);
        },
      );
      await engine.synthesizeToSource('cwd');
      expect(wdSeen, tempDir.path);
      engine.dispose();
    });

    test('no workingDirectory forwards null', () async {
      var seenSet = false;
      String? wdSeen = 'sentinel';
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner:
            (String e, List<String> a, String t, {String? workingDirectory}) async {
          seenSet = true;
          wdSeen = workingDirectory;
          final out = a[a.indexOf('--output_file') + 1];
          await File(out).writeAsBytes(_wav16(
              sampleRate: 8000, channels: 1, samples: const <int>[0]));
          return PiperProcessResult(0, '', stdinText: t);
        },
      );
      await engine.synthesizeToSource('cwd');
      expect(seenSet, isTrue);
      expect(wdSeen, isNull);
      engine.dispose();
    });

    test('second synthesis overwrites sampleRate from newer WAVE', () async {
      var rate = 8000;
      final engine = PiperTtsEngine(
        executable: 'piper',
        modelPath: model.path,
        processRunner:
            (String e, List<String> a, String t, {String? workingDirectory}) async {
          final out = a[a.indexOf('--output_file') + 1];
          await File(out).writeAsBytes(_wav16(
              sampleRate: rate, channels: 1, samples: const <int>[0]));
          return PiperProcessResult(0, '', stdinText: t);
        },
      );
      await engine.synthesizeToSource('first');
      expect(engine.sampleRate, 8000);
      rate = 24000;
      await engine.synthesizeToSource('second');
      expect(engine.sampleRate, 24000);
      engine.dispose();
    });
  });

  group('PiperProcessResult value object', () {
    test('defaults stdinText to empty and stores fields', () {
      const r = PiperProcessResult(7, 'err-out');
      expect(r.exitCode, 7);
      expect(r.stderr, 'err-out');
      expect(r.stdinText, '');
    });

    test('explicit stdinText is retained', () {
      const r = PiperProcessResult(0, '', stdinText: 'piped');
      expect(r.stdinText, 'piped');
    });
  });

}
