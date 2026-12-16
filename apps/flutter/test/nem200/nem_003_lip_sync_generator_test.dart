// SPDX-License-Identifier: MIT

// Deterministic unit tests for the edge cases of LipSyncGenerator. Only its
// public API is exercised: constructor (actorId / source / abort / windowMs /
// now / seqOffset / emitResetOnDone), frames() and nextSeq.

import 'dart:math';

import 'package:anima_control/speech/lip_sync_generator.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:anima_control/speech/viseme_analyzer.dart';
import 'package:flutter_test/flutter_test.dart';

MemoryPcmSource _pcm(List<double> samples,
        {int sampleRate = 16000, int channels = 1}) =>
    MemoryPcmSource(
      sampleRate: sampleRate,
      channels: channels,
      samples: samples,
    );

/// A sine wave at [frequencyHz] with amplitude [amp] over [durationMs].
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

bool _monotonic(List<int> seq) {
  for (var i = 1; i < seq.length; i++) {
    if (seq[i] <= seq[i - 1]) return false;
  }
  return true;
}

void main() {
  group('LipSyncGenerator edge cases', () {
    test('empty PCM yields no frames', () async {
      final gen = LipSyncGenerator(
        actorId: 'a',
        source: _pcm(const [], sampleRate: 16000),
        abort: AbortHandle(),
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      expect(await gen.frames().toList(), isEmpty);
    });

    test('silent 16kHz PCM yields zero-level frames with zero visemes', () async {
      final gen = LipSyncGenerator(
        actorId: 'a',
        source: _pcm(List.filled(800, 0.0), sampleRate: 16000),
        abort: AbortHandle(),
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      final frames = await gen.frames().toList();
      expect(frames, isNotEmpty);
      expect(frames.every((f) => f.level == 0.0), isTrue);
      expect(frames.every((f) => f.visemes!.maxWeight == 0.0), isTrue);
      expect(frames.last.level, 0.0);
    });

    test('voiced 16kHz PCM yields non-null visemes and clamped levels', () async {
      final pcm = _sine(
        frequencyHz: 800,
        sampleRate: 16000,
        amp: 0.5,
        durationMs: 200,
      );
      final gen = LipSyncGenerator(
        actorId: 'a',
        source: _pcm(pcm, sampleRate: 16000),
        abort: AbortHandle(),
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      final frames = await gen.frames().toList();
      expect(frames, isNotEmpty);
      expect(frames.every((f) => f.level >= 0.0 && f.level <= 1.0), isTrue);
      expect(frames.every((f) => f.visemes != null), isTrue);
      expect(frames.any((f) => f.visemes!.maxWeight > 0), isTrue);
      expect(_monotonic(frames.map((f) => f.seq).toList()), isTrue);
    });

    test('seq stays monotonic across utterances via fresh generator + offset', () async {
      LipSyncGenerator gen(int offset) => LipSyncGenerator(
            actorId: 'a',
            source: _pcm(List.filled(800, 0.5), sampleRate: 16000),
            abort: AbortHandle(),
            windowMs: 50,
            seqOffset: offset,
            now: () => DateTime.fromMillisecondsSinceEpoch(0),
          );
      final first = await gen(0).frames().toList();
      final second = await gen(first.length).frames().toList();
      final all = [...first, ...second];
      expect(_monotonic(all.map((f) => f.seq).toList()), isTrue);
    });

    test('emitResetOnDone yields a zero-RMS reset frame when last level > 0', () async {
      final gen = LipSyncGenerator(
        actorId: 'a',
        source: _pcm(List.filled(1600, 0.5), sampleRate: 16000),
        abort: AbortHandle(),
        windowMs: 50,
        emitResetOnDone: true,
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      final frames = await gen.frames().toList();
      expect(frames, isNotEmpty);
      expect(frames.last.level, 0.0);
      expect(frames.last.visemes, VisemeWeights.zero);
      expect(_monotonic(frames.map((f) => f.seq).toList()), isTrue);
    });

    test('low sample rate yields null visemes fallback', () async {
      final pcm = _sine(
        frequencyHz: 200,
        sampleRate: 800,
        amp: 0.5,
        durationMs: 400,
      );
      final gen = LipSyncGenerator(
        actorId: 'a',
        source: _pcm(pcm, sampleRate: 800),
        abort: AbortHandle(),
        windowMs: 50,
        now: () => DateTime.fromMillisecondsSinceEpoch(0),
      );
      final frames = await gen.frames().toList();
      expect(frames, isNotEmpty);
      expect(frames.every((f) => f.visemes == null), isTrue);
      expect(frames.every((f) => f.level >= 0.0 && f.level <= 1.0), isTrue);
      expect(_monotonic(frames.map((f) => f.seq).toList()), isTrue);
    });
  });
}
