// SPDX-License-Identifier: MIT

// Deterministic integration tests for the viseme-to-lip-sync pipeline:
// SpectralVisemeAnalyzer -> VisemeDriver -> VisemeTap -> LipSyncGenerator
// -> LipSyncController, using only synthetic PCM. No daemon, no audio device.

import 'dart:math';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/speech/lip_sync_generator.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:anima_control/speech/viseme_analyzer.dart';
import 'package:anima_control/ui/lip_sync_controller.dart';

MemoryPcmSource _pcm(List<double> samples,
    {int sampleRate = 16000, int channels = 1}) {
  return MemoryPcmSource(
    sampleRate: sampleRate,
    channels: channels,
    samples: samples,
  );
}

List<double> _sine({
  required double frequencyHz,
  required int sampleRate,
  required double amp,
  required int durationMs,
}) {
  final count = (sampleRate * durationMs / 1000).round();
  return List.generate(count, (i) {
    return amp * sin(2 * pi * frequencyHz * i / sampleRate);
  });
}

/// Two-formant vowel-A-ish signal: sines at F1 (800 Hz) and F2 (1200 Hz).
List<double> _formantSignal({
  required int sampleRate,
  required int durationMs,
}) {
  final count = (sampleRate * durationMs / 1000).round();
  return List.generate(count, (i) {
    final t = i / sampleRate;
    return 0.3 * sin(2 * pi * 800 * t) + 0.3 * sin(2 * pi * 1200 * t);
  });
}

Future<List<LipSyncRmsData>> _collect(LipSyncGenerator generator) async {
  final frames = <LipSyncRmsData>[];
  await for (final frame in generator.frames()) {
    frames.add(frame);
  }
  return frames;
}

bool _weightsInUnit(List<double> weights) {
  return weights.every((w) => w.isFinite && w >= 0.0 && w <= 1.0);
}

void main() {
  group('VisemeTap + LipSyncGenerator synthetic PCM', () {
    test('silence yields zero-level frames with zero visemes', () async {
      final source = _pcm(List<double>.filled(1600, 0.0));
      final abort = AbortHandle();
      final generator = LipSyncGenerator(
        actorId: 'actor',
        source: source,
        abort: abort,
        now: () => DateTime.fromMillisecondsSinceEpoch(1000),
      );
      final frames = await _collect(generator);
      expect(frames, isNotEmpty);
      for (final frame in frames) {
        expect(frame.level, equals(0.0));
        expect(frame.visemes, isNotNull);
        expect(_weightsInUnit([
          frame.visemes!.aa,
          frame.visemes!.ih,
          frame.visemes!.ou,
          frame.visemes!.ee,
          frame.visemes!.oh,
        ]), isTrue);
        expect(frame.visemes!.maxWeight, equals(0.0));
      }
    });

    test('low-frequency sine tone keeps level and visemes in [0, 1]', () async {
      final source = _pcm(_sine(
        frequencyHz: 300,
        sampleRate: 16000,
        amp: 0.5,
        durationMs: 500,
      ));
      final abort = AbortHandle();
      final generator = LipSyncGenerator(
        actorId: 'actor',
        source: source,
        abort: abort,
        now: () => DateTime.fromMillisecondsSinceEpoch(1000),
      );
      final frames = await _collect(generator);
      expect(frames, isNotEmpty);
      for (final frame in frames) {
        expect(frame.level, greaterThanOrEqualTo(0.0));
        expect(frame.level, lessThanOrEqualTo(1.0));
        expect(frame.visemes, isNotNull);
        expect(_weightsInUnit([
          frame.visemes!.aa,
          frame.visemes!.ih,
          frame.visemes!.ou,
          frame.visemes!.ee,
          frame.visemes!.oh,
        ]), isTrue);
      }
    });

    test('mid-frequency sine tone keeps level and visemes in [0, 1]', () async {
      final source = _pcm(_sine(
        frequencyHz: 1000,
        sampleRate: 16000,
        amp: 0.5,
        durationMs: 500,
      ));
      final abort = AbortHandle();
      final generator = LipSyncGenerator(
        actorId: 'actor',
        source: source,
        abort: abort,
        now: () => DateTime.fromMillisecondsSinceEpoch(1000),
      );
      final frames = await _collect(generator);
      expect(frames, isNotEmpty);
      for (final frame in frames) {
        expect(frame.level, greaterThanOrEqualTo(0.0));
        expect(frame.level, lessThanOrEqualTo(1.0));
        expect(frame.visemes, isNotNull);
        expect(_weightsInUnit([
          frame.visemes!.aa,
          frame.visemes!.ih,
          frame.visemes!.ou,
          frame.visemes!.ee,
          frame.visemes!.oh,
        ]), isTrue);
      }
    });

    test('high-frequency sine tone keeps level and visemes in [0, 1]', () async {
      final source = _pcm(_sine(
        frequencyHz: 3000,
        sampleRate: 16000,
        amp: 0.5,
        durationMs: 500,
      ));
      final abort = AbortHandle();
      final generator = LipSyncGenerator(
        actorId: 'actor',
        source: source,
        abort: abort,
        now: () => DateTime.fromMillisecondsSinceEpoch(1000),
      );
      final frames = await _collect(generator);
      expect(frames, isNotEmpty);
      for (final frame in frames) {
        expect(frame.level, greaterThanOrEqualTo(0.0));
        expect(frame.level, lessThanOrEqualTo(1.0));
        expect(frame.visemes, isNotNull);
        expect(_weightsInUnit([
          frame.visemes!.aa,
          frame.visemes!.ih,
          frame.visemes!.ou,
          frame.visemes!.ee,
          frame.visemes!.oh,
        ]), isTrue);
      }
    });

    test('clipped max-amplitude PCM clamps level to 1.0 and visemes to [0, 1]',
        () async {
      final source = _pcm(List<double>.filled(1600, 1.0));
      final abort = AbortHandle();
      final generator = LipSyncGenerator(
        actorId: 'actor',
        source: source,
        abort: abort,
        now: () => DateTime.fromMillisecondsSinceEpoch(1000),
      );
      final frames = await _collect(generator);
      expect(frames, isNotEmpty);
      for (final frame in frames) {
        expect(frame.level, equals(1.0));
        expect(frame.visemes, isNotNull);
        expect(_weightsInUnit([
          frame.visemes!.aa,
          frame.visemes!.ih,
          frame.visemes!.ou,
          frame.visemes!.ee,
          frame.visemes!.oh,
        ]), isTrue);
      }
    });

    test('empty PCM buffer yields no frames', () async {
      final source = _pcm(<double>[]);
      final abort = AbortHandle();
      final generator = LipSyncGenerator(
        actorId: 'actor',
        source: source,
        abort: abort,
        now: () => DateTime.fromMillisecondsSinceEpoch(1000),
      );
      final frames = await _collect(generator);
      expect(frames, isEmpty);
    });

    test('odd-length PCM buffer is handled without throwing', () async {
      // 801 samples = one full 800-sample window plus a trailing partial window.
      final source = _pcm(List<double>.filled(801, 0.5));
      final abort = AbortHandle();
      final generator = LipSyncGenerator(
        actorId: 'actor',
        source: source,
        abort: abort,
        now: () => DateTime.fromMillisecondsSinceEpoch(1000),
      );
      final frames = await _collect(generator);
      expect(frames, isNotEmpty);
      for (final frame in frames) {
        expect(frame.level, greaterThanOrEqualTo(0.0));
        expect(frame.level, lessThanOrEqualTo(1.0));
        expect(frame.visemes, isNotNull);
        expect(_weightsInUnit([
          frame.visemes!.aa,
          frame.visemes!.ih,
          frame.visemes!.ou,
          frame.visemes!.ee,
          frame.visemes!.oh,
        ]), isTrue);
      }
    });

    test('formant-rich signal produces non-zero visemes in [0, 1]', () async {
      final source = _pcm(_formantSignal(sampleRate: 16000, durationMs: 500));
      final abort = AbortHandle();
      final generator = LipSyncGenerator(
        actorId: 'actor',
        source: source,
        abort: abort,
        now: () => DateTime.fromMillisecondsSinceEpoch(1000),
      );
      final frames = await _collect(generator);
      expect(frames, isNotEmpty);
      expect(frames.any((f) => f.visemes!.maxWeight > 0), isTrue);
      for (final frame in frames) {
        expect(_weightsInUnit([
          frame.visemes!.aa,
          frame.visemes!.ih,
          frame.visemes!.ou,
          frame.visemes!.ee,
          frame.visemes!.oh,
        ]), isTrue);
      }
    });
  });

  group('VisemeWeights clamping [0, 1]', () {
    test('clamps out-of-range and non-finite weights to [0, 1]', () {
      final w = VisemeWeights(
        aa: double.nan,
        ih: -100.0,
        ou: 500.0,
        ee: double.negativeInfinity,
        oh: double.infinity,
      );
      expect(w.aa, equals(0.0));
      expect(w.ih, equals(0.0));
      expect(w.ou, equals(1.0));
      expect(w.ee, equals(0.0));
      expect(w.oh, equals(0.0));
      expect(w.maxWeight, equals(1.0));
    });
  });

  group('Decay back to silence', () {
    test('viseme weights decay to zero after voiced input stops', () {
      final driver = VisemeDriver();
      driver.update(
        rawWeights: {'A': 1.0, 'E': 0.0, 'I': 0.0, 'O': 0.0, 'U': 0.0},
        volume: 1.0,
        nowMs: 0,
        dtSeconds: 0.1,
      );
      for (final nowMs in [200, 400, 600]) {
        driver.update(
          rawWeights: {'A': 0.0, 'E': 0.0, 'I': 0.0, 'O': 0.0, 'U': 0.0},
          volume: 0.0,
          nowMs: nowMs,
          dtSeconds: 100.0,
        );
      }
      final decayed = driver.update(
        rawWeights: {'A': 0.0, 'E': 0.0, 'I': 0.0, 'O': 0.0, 'U': 0.0},
        volume: 0.0,
        nowMs: 800,
        dtSeconds: 0.1,
      );
      expect(decayed.aa, equals(0.0));
      expect(decayed.ee, equals(0.0));
      expect(decayed.ih, equals(0.0));
      expect(decayed.oh, equals(0.0));
      expect(decayed.ou, equals(0.0));
    });
  });

  group('LipSyncController listener updates', () {
    test('delivers frames to listener with monotonic seq', () async {
      final samples = _sine(
        frequencyHz: 300,
        sampleRate: 16000,
        amp: 0.5,
        durationMs: 200,
      );
      final engine = _FakeEngine(samples);
      final controller = LipSyncController(
        actorId: 'actor',
        engine: engine,
        now: () => DateTime.fromMillisecondsSinceEpoch(1000),
      );
      addTearDown(controller.dispose);

      final frames = <LipSyncRmsData>[];
      final sub = controller.frames.listen(frames.add);
      addTearDown(sub.cancel);

      await controller.speak('hello');

      expect(frames, isNotEmpty);
      final seqs = frames.map((f) => f.seq).toList();
      for (var i = 1; i < seqs.length; i++) {
        expect(seqs[i], greaterThan(seqs[i - 1]));
      }
      for (final frame in frames) {
        expect(frame.actorId, equals('actor'));
        expect(frame.level, greaterThanOrEqualTo(0.0));
        expect(frame.level, lessThanOrEqualTo(1.0));
        if (frame.visemes != null) {
          expect(_weightsInUnit([
            frame.visemes!.aa,
            frame.visemes!.ih,
            frame.visemes!.ou,
            frame.visemes!.ee,
            frame.visemes!.oh,
          ]), isTrue);
        }
      }
    });
  });
}

class _FakeEngine extends TtsEngine {
  _FakeEngine(this._samples);
  final List<double> _samples;

  @override
  String get id => 'fake';

  @override
  int get sampleRate => 16000;

  @override
  Future<Float32List> synthesize(String text) async =>
      Float32List.fromList(_samples);

  @override
  Future<PcmSource> synthesizeToSource(String text) async =>
      _pcm(_samples, sampleRate: 16000);

  @override
  void dispose() {}
}
