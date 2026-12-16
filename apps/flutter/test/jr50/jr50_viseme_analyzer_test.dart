// SPDX-License-Identifier: MIT

// Deterministic unit tests for the client-local viseme pipeline in
// `lib/speech/viseme_analyzer.dart`: `VisemeDriver`, `VisemeWeights` and
// `SpectralVisemeAnalyzer`. No daemon, no audio device, no stream — every
// case feeds a fixed frame and asserts exact weights.

import 'dart:math';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/speech/viseme_analyzer.dart';

void main() {
  group('VisemeWeights bounds and round-trip', () {
    test('clamps to [0, 1] and maps non-finite to zero', () {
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

    test('round-trips through JSON', () {
      final w = VisemeWeights(aa: 0.3, ih: 0.1, ou: 0.0, ee: 0.7, oh: 0.2);
      final copy = VisemeWeights.fromJson(w.toJson());
      expect(copy.aa, equals(0.3));
      expect(copy.ih, equals(0.1));
      expect(copy.ou, equals(0.0));
      expect(copy.ee, equals(0.7));
      expect(copy.oh, equals(0.2));
    });
  });

  group('VisemeDriver empty / silence', () {
    test('empty and all-zero PCM frames yield silence without throwing', () {
      final analyzer = SpectralVisemeAnalyzer(sampleRate: 16000);

      final empty = analyzer.analyzePcm16(Int16List.fromList([]));
      expect(empty.volume, equals(0.0));
      expect(empty.rawWeights['A'], equals(0.0));
      expect(empty.rawWeights['S'], equals(0.0));

      final silent = analyzer.analyzePcm16(Int16List.fromList([0, 0, 0, 0]));
      expect(silent.volume, equals(0.0));
      expect(silent.rawWeights.values.every((v) => v == 0.0), isTrue);

      final driver = VisemeDriver();
      final out = driver.update(
        rawWeights: silent.rawWeights.cast<String, double>(),
        volume: 0.0,
        nowMs: 0,
        dtSeconds: 0.1,
      );
      expect(out.aa, equals(0.0));
      expect(out.ee, equals(0.0));
      expect(out.ih, equals(0.0));
      expect(out.oh, equals(0.0));
      expect(out.ou, equals(0.0));
    });
  });

  group('VisemeDriver Nyquist guard and voiced input', () {
    test('low sample rate cannot resolve vowels; 16 kHz voiced PCM does', () {
      expect(SpectralVisemeAnalyzer(sampleRate: 1000).canResolveVowels, isFalse);
      expect(SpectralVisemeAnalyzer(sampleRate: 16000).canResolveVowels,
          isTrue);

      // ~800 Hz sine near vowel A's first formant at 16 kHz.
      final pcm = Int16List(80);
      for (var i = 0; i < pcm.length; i++) {
        pcm[i] = (10000 *
                sin(2 * 3.141592653589793 * 800 * i / 16000))
            .round();
      }
      final frame = SpectralVisemeAnalyzer(sampleRate: 16000)
          .analyzePcm16(pcm);
      expect(frame.volume.isFinite, isTrue);
      expect(frame.volume, greaterThan(0.0));
      final hasVowel =
          frame.rawWeights.entries.where((e) => e.key != 'S').any((e) =>
              e.value.isFinite && e.value > 0.0);
      expect(hasVowel, isTrue);

      final driver = VisemeDriver();
      final weights = driver.update(
        rawWeights: frame.rawWeights.cast<String, double>(),
        volume: frame.volume,
        nowMs: 0,
        dtSeconds: 0.1,
      );
      expect(weights.maxWeight, greaterThan(0.0));
    });
  });

  group('VisemeDriver top-two gate', () {
    test('winner capped at 0.7 gain (<= 0.49 out), runner-up <= 0.245 out, '
        'others exactly zero', () {
      final driver = VisemeDriver();
      final weights = driver.update(
        rawWeights: {'A': 1.0, 'E': 0.8, 'I': 0.0, 'O': 0.0, 'U': 0.0},
        volume: 1.0,
        nowMs: 0,
        dtSeconds: 100.0,
      );
      // out(i) = state * 0.7; winner target min(0.7, strongest) -> <= 0.49.
      expect(weights.aa, lessThanOrEqualTo(0.49));
      expect(weights.aa, greaterThan(0.0));
      // runner-up target min(0.35, second * 0.6) -> <= 0.245.
      expect(weights.ee, lessThanOrEqualTo(0.245));
      expect(weights.ee, greaterThan(0.0));
      // the other three vowels are never in the top two.
      expect(weights.ih, equals(0.0));
      expect(weights.oh, equals(0.0));
      expect(weights.ou, equals(0.0));
    });
  });

  group('VisemeDriver silence hold and reset', () {
    test('quiet frames beyond the 160 ms hold decay smoothed weights to zero',
        () {
      final driver = VisemeDriver();
      driver.update(
        rawWeights: {'A': 1.0, 'E': 0.0, 'I': 0.0, 'O': 0.0, 'U': 0.0},
        volume: 1.0,
        nowMs: 0,
        dtSeconds: 100.0,
      );

      // three silent frames well past the 160 ms hold.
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

    test('reset() immediately clears smoothed state to zero', () {
      final driver = VisemeDriver();
      driver.update(
        rawWeights: {'A': 1.0, 'E': 0.0, 'I': 0.0, 'O': 0.0, 'U': 0.0},
        volume: 1.0,
        nowMs: 0,
        dtSeconds: 100.0,
      );

      driver.reset();

      final after = driver.update(
        rawWeights: {'A': 0.0, 'E': 0.0, 'I': 0.0, 'O': 0.0, 'U': 0.0},
        volume: 0.0,
        nowMs: 1000,
        dtSeconds: 0.1,
      );
      expect(after.aa, equals(0.0));
      expect(after.ee, equals(0.0));
      expect(after.ih, equals(0.0));
      expect(after.oh, equals(0.0));
      expect(after.ou, equals(0.0));
    });
  });

  group('VisemeDriver extreme PCM values', () {
    test('int16 min/max produce finite weights in [0, 1]', () {
      final analyzer = SpectralVisemeAnalyzer(sampleRate: 16000);
      final frame = analyzer.analyzePcm16(
        Int16List.fromList([-32768, 32767, -32768, 32767]),
      );
      expect(frame.volume.isFinite, isTrue);
      expect(frame.volume, greaterThanOrEqualTo(0.0));
      expect(frame.volume, lessThanOrEqualTo(1.0));
      expect(frame.rawWeights.values.every((v) => v.isFinite), isTrue);

      final driver = VisemeDriver();
      final weights = driver.update(
        rawWeights: frame.rawWeights.cast<String, double>(),
        volume: frame.volume,
        nowMs: 0,
        dtSeconds: 0.1,
      );
      for (final v in [
        weights.aa,
        weights.ih,
        weights.ou,
        weights.ee,
        weights.oh
      ]) {
        expect(v.isFinite, isTrue);
        expect(v, greaterThanOrEqualTo(0.0));
        expect(v, lessThanOrEqualTo(1.0));
      }
    });
  });
}
