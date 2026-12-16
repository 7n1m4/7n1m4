// SPDX-License-Identifier: MIT

import 'dart:typed_data';

import 'package:anima_control/speech/pcm_source.dart';
import 'package:flutter_test/flutter_test.dart';

class _FakeEngine extends TtsEngine {
  _FakeEngine({
    this.result,
    this.error,
    this.rateBefore = 0,
    this.rateAfter,
    this.engineId = 'fake-engine',
  });

  Float32List? result;
  Object? error;
  int rateBefore;
  int? rateAfter;
  String engineId;
  String? lastText;
  int synthCalls = 0;
  bool disposed = false;

  @override
  String get id => engineId;

  @override
  int get sampleRate => rateBefore;

  @override
  Future<Float32List> synthesize(String text) async {
    synthCalls++;
    lastText = text;
    final e = error;
    if (e != null) throw e;
    if (rateAfter != null) rateBefore = rateAfter!;
    return result ?? Float32List(0);
  }

  @override
  void dispose() => disposed = true;
}

void main() {
  group('TtsEngineUnavailable', () {
    test('toString prefixes reason exactly', () {
      expect(const TtsEngineUnavailable('libpiper.so missing').toString(),
          'TtsEngineUnavailable: libpiper.so missing');
    });

    test('toString with empty reason still emits prefix and colon-space', () {
      expect(const TtsEngineUnavailable('').toString(),
          'TtsEngineUnavailable: ');
    });

    test('toString preserves reason verbatim (spaces, newlines, unicode)', () {
      const reason = 'model  missing\né 🎙';
      const err = TtsEngineUnavailable(reason);
      expect(err.toString(), 'TtsEngineUnavailable: $reason');
      expect(err.reason, reason);
    });

    test('toString via string interpolation and is Exception', () {
      const err = TtsEngineUnavailable('no model');
      expect('$err', 'TtsEngineUnavailable: no model');
      expect(err, isA<Exception>());
    });

    test('const instances with same reason are canonicalized identical', () {
      expect(
        identical(
          const TtsEngineUnavailable('x'),
          const TtsEngineUnavailable('x'),
        ),
        isTrue,
      );
      expect(
        identical(
          const TtsEngineUnavailable('x'),
          const TtsEngineUnavailable('y'),
        ),
        isFalse,
      );
    });

    test('thrown and caught preserves type and message', () {
      expect(
        () => throw const TtsEngineUnavailable('gone'),
        throwsA(isA<TtsEngineUnavailable>()
            .having((e) => e.reason, 'reason', 'gone')
            .having((e) => e.toString(), 'toString',
                'TtsEngineUnavailable: gone')),
      );
    });
  });

  group('AbortHandle', () {
    test('starts not aborted', () {
      expect(AbortHandle().isAborted, isFalse);
    });

    test('abort flips to true and is idempotent', () {
      final h = AbortHandle();
      h.abort();
      expect(h.isAborted, isTrue);
      h.abort();
      expect(h.isAborted, isTrue);
    });

    test('handles are independent', () {
      final a = AbortHandle();
      final b = AbortHandle();
      a.abort();
      expect(a.isAborted, isTrue);
      expect(b.isAborted, isFalse);
    });
  });

  group('MemoryPcmSource', () {
    test('reports sampleRate and channels as given', () {
      final s = MemoryPcmSource(
        sampleRate: 22050,
        channels: 2,
        samples: const [0.0],
      );
      expect(s.sampleRate, 22050);
      expect(s.channels, 2);
      expect(s, isA<PcmSource>());
    });

    test('open emits all samples in order then closes', () async {
      final s = MemoryPcmSource(
        sampleRate: 16000,
        channels: 1,
        samples: const [0.0, 0.5, -0.5, 1.0, -1.0],
      );
      expect(await s.open().toList(), [0.0, 0.5, -0.5, 1.0, -1.0]);
    });

    test('open on empty source completes with no values', () async {
      final s = MemoryPcmSource(
        sampleRate: 8000,
        channels: 1,
        samples: const [],
      );
      expect(await s.open().toList(), isEmpty);
    });

    test('open can be called repeatedly, each a fresh full stream', () async {
      final s = MemoryPcmSource(
        sampleRate: 16000,
        channels: 1,
        samples: const [0.25, -0.25],
      );
      expect(await s.open().toList(), [0.25, -0.25]);
      expect(await s.open().toList(), [0.25, -0.25]);
    });

    test('concurrent opens each deliver full sequence independently', () async {
      final s = MemoryPcmSource(
        sampleRate: 16000,
        channels: 1,
        samples: const [0.1, 0.2, 0.3],
      );
      final results = await Future.wait([
        s.open().toList(),
        s.open().toList(),
      ]);
      expect(results, [
        [0.1, 0.2, 0.3],
        [0.1, 0.2, 0.3],
      ]);
    });

    test('constructor defensively copies: later mutation of input not seen', () async {
      final samples = <double>[0.1, 0.2];
      final s = MemoryPcmSource(sampleRate: 16000, channels: 1, samples: samples);
      samples.add(0.99);
      samples[0] = -9.0;
      expect(await s.open().toList(), [0.1, 0.2]);
    });

    test('preserves extreme/precise values exactly', () async {
      const vals = [1.0, -1.0, 0.0, 1e-9, -1e-9, 3.141592653589793];
      final s = MemoryPcmSource(sampleRate: 1, channels: 1, samples: vals);
      expect(await s.open().toList(), vals);
    });

    test('zero sampleRate/channels stored as-is (no validation)', () {
      final s = MemoryPcmSource(sampleRate: 0, channels: 0, samples: const []);
      expect(s.sampleRate, 0);
      expect(s.channels, 0);
    });
  });

  group('TtsEngine.synthesizeToSource default', () {
    test('wraps synthesized samples in mono MemoryPcmSource at engine rate', () async {
      final engine = _FakeEngine(
        result: Float32List.fromList([0.0, 0.5, -0.5]),
        rateBefore: 22050,
      );
      final source = await engine.synthesizeToSource('hello');
      expect(source, isA<MemoryPcmSource>());
      expect(source.sampleRate, 22050);
      expect(source.channels, 1);
      expect(await source.open().toList(), [0.0, 0.5, -0.5]);
      expect(engine.lastText, 'hello');
      expect(engine.synthCalls, 1);
    });

    test('snapshots sampleRate after synthesize, not before', () async {
      final engine = _FakeEngine(
        result: Float32List.fromList([0.1]),
        rateBefore: 0,
        rateAfter: 44100,
      );
      final source = await engine.synthesizeToSource('hi');
      expect(engine.sampleRate, 44100);
      expect(source.sampleRate, 44100);
    });

    test('empty synthesis yields empty mono source', () async {
      final engine = _FakeEngine(result: Float32List(0), rateBefore: 16000);
      final source = await engine.synthesizeToSource('');
      expect(await source.open().toList(), isEmpty);
      expect(source.channels, 1);
      expect(engine.lastText, '');
    });

    test('Float32 precision values pass through as doubles', () async {
      final engine = _FakeEngine(
        result: Float32List.fromList([0.1, -0.2]),
        rateBefore: 16000,
      );
      final source = await engine.synthesizeToSource('x');
      final values = await source.open().toList();
      expect(values, Float32List.fromList([0.1, -0.2]).toList());
    });

    test('synthesize error propagates unchanged (not fabricated/wrapped)', () async {
      const err = TtsEngineUnavailable('native missing');
      final engine = _FakeEngine(error: err, rateBefore: 16000);
      await expectLater(
        engine.synthesizeToSource('hello'),
        throwsA(isA<TtsEngineUnavailable>()
            .having((e) => e.reason, 'reason', 'native missing')
            .having((e) => e.toString(), 'toString',
                'TtsEngineUnavailable: native missing')),
      );
      expect(engine.synthCalls, 1);
    });

    test('arbitrary synthesize error propagates by identity', () async {
      final err = StateError('boom');
      final engine = _FakeEngine(error: err);
      await expectLater(engine.synthesizeToSource('t'), throwsA(same(err)));
    });

    test('returned source is independent: re-open yields same samples', () async {
      final engine = _FakeEngine(
        result: Float32List.fromList([0.3, 0.4]),
        rateBefore: 8000,
      );
      final source = await engine.synthesizeToSource('t');
      expect(await source.open().toList(), await source.open().toList());
    });

    test('engine metadata: id and dispose via fake implementation', () {
      final engine = _FakeEngine(engineId: 'piper-test');
      expect(engine.id, 'piper-test');
      expect(engine.disposed, isFalse);
      engine.dispose();
      expect(engine.disposed, isTrue);
    });
  });
}
