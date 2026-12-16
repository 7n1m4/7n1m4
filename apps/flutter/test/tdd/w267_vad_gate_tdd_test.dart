// SPDX-License-Identifier: MIT
// L27 W267: pcm16Rms empty/odd/multi-channel branches (line 33) and
// _chunkDuration zero-rate / zero-perChannel branches (line 161), plus
// exact entry/exit/hangover/pre-roll boundaries and estimated durations.

import 'dart:typed_data';

import 'package:anima_control/features/speech/vad_gate.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

MicChunk chunk(List<int> samples, {int sampleRate = 16000, int channels = 1}) {
  final data = ByteData(samples.length * 2);
  for (var i = 0; i < samples.length; i++) {
    data.setInt16(i * 2, samples[i], Endian.little);
  }
  return MicChunk(
    pcm16Bytes: data.buffer.asUint8List(),
    sampleRate: sampleRate,
    channels: channels,
  );
}

MicChunk frame(int amplitude, int count,
        {int sampleRate = 16000, int channels = 1}) =>
    chunk(List<int>.filled(count, amplitude),
        sampleRate: sampleRate, channels: channels);

VadGate gate({
  double entry = 0.05,
  double exit = 0.02,
  Duration hangover = const Duration(milliseconds: 400),
  Duration preRoll = const Duration(milliseconds: 80),
  Duration? frameDuration = const Duration(milliseconds: 20),
}) =>
    VadGate(
      entryLevel: entry,
      exitLevel: exit,
      hangover: hangover,
      preRoll: preRoll,
      frameDuration: frameDuration,
    );

void main() {
  group('pcm16Rms line-33 empty branch', () {
    test('empty bytes return exactly 0', () {
      expect(pcm16Rms(chunk(<int>[])), 0);
    });

    test('single trailing byte (0 samples) returns 0', () {
      final c = MicChunk(pcm16Bytes: Uint8List.fromList([0xFF]), sampleRate: 16000);
      expect(pcm16Rms(c), 0);
    });

    test('odd byte count ignores trailing byte', () {
      final base = chunk(<int>[16384, 16384]);
      final odd = MicChunk(
        pcm16Bytes: Uint8List.fromList(<int>[...base.pcm16Bytes, 0xFF]),
        sampleRate: 16000,
      );
      expect(pcm16Rms(odd), closeTo(0.5, 1e-12));
      expect(pcm16Rms(odd), pcm16Rms(base));
    });

    test('multi-channel interleaved samples are pooled', () {
      // L=16384 (0.5), R=0 -> RMS sqrt((.25+0)/2).
      expect(pcm16Rms(chunk(<int>[16384, 0], channels: 2)),
          closeTo(0.3535533905932738, 1e-12));
      // All channels loud still 0.5 regardless of channel count.
      expect(pcm16Rms(chunk(<int>[16384, 16384, 16384, 16384], channels: 4)),
          closeTo(0.5, 1e-12));
    });

    test('negative full-scale squares to positive RMS, -1 is tiny', () {
      expect(pcm16Rms(chunk(<int>[-32768])), closeTo(1.0, 1e-12));
      expect(pcm16Rms(chunk(<int>[-1])), closeTo(1 / 32768, 1e-12));
      expect(pcm16Rms(chunk(<int>[32767])), closeTo(32767 / 32768, 1e-12));
    });

    test('alternating extremes RMS uses every sample', () {
      expect(pcm16Rms(chunk(<int>[16384, -16384, 0, 0])), closeTo(sqrtHalfQuarter(), 1e-12));
    });
  });

  group('line-161 _chunkDuration fallback (frameDuration null)', () {
    test('zero sampleRate: silence duration is zero, hangover never expires', () {
      final g = gate(frameDuration: null, hangover: Duration.zero);
      final speech = frame(8000, 320);
      expect(g.filter(speech), hasLength(1));
      // Even with zero hangover, a 0-duration silent chunk never exceeds it.
      for (var i = 0; i < 5; i++) {
        expect(g.filter(frame(0, 320, sampleRate: 0)), hasLength(1));
      }
    });

    test('negative sampleRate: same zero-duration behaviour', () {
      final g = gate(frameDuration: null, hangover: Duration.zero);
      expect(g.filter(frame(8000, 320)), hasLength(1));
      expect(g.filter(frame(0, 320, sampleRate: -16000)), hasLength(1));
      expect(g.filter(frame(0, 320, sampleRate: -1)), hasLength(1));
    });

    test('empty chunk (perChannel == 0) has zero duration in hangover', () {
      final g = gate(frameDuration: null, hangover: Duration.zero);
      expect(g.filter(frame(8000, 320)), hasLength(1));
      expect(g.filter(chunk(<int>[])), hasLength(1));
      // 1-byte chunk also has 0 samples.
      final one = MicChunk(pcm16Bytes: Uint8List.fromList([9]), sampleRate: 16000);
      expect(g.filter(one), hasLength(1));
    });

    test('channels exceeding sample count gives perChannel 0 -> zero duration', () {
      final g = gate(frameDuration: null, hangover: Duration.zero);
      expect(g.filter(frame(8000, 320)), hasLength(1));
      // 1 sample across 4 channels -> 1 ~/ 4 == 0.
      expect(g.filter(chunk(<int>[0], channels: 4)), hasLength(1));
      expect(g.filter(chunk(<int>[0, 0], channels: 4)), hasLength(1));
    });

    test('channels <= 0 falls back to total samples for duration', () {
      // 320 samples, channels 0/-3 -> perChannel=320 -> 20ms each.
      // hangover 40ms: two silent pass (20,40 not >40), third closes.
      for (final ch in <int>[0, -3]) {
        final g = gate(frameDuration: null, hangover: const Duration(milliseconds: 40));
        expect(g.filter(frame(8000, 320)), hasLength(1));
        expect(g.filter(frame(0, 320, channels: ch)), hasLength(1));
        expect(g.filter(frame(0, 320, channels: ch)), hasLength(1));
        expect(g.filter(frame(0, 320, channels: ch)), isEmpty);
      }
    });

    test('estimated duration from sampleRate: 320@16k = 20ms hangover expiry', () {
      final g = gate(frameDuration: null, hangover: const Duration(milliseconds: 40));
      expect(g.filter(frame(8000, 320)), hasLength(1));
      expect(g.filter(frame(0, 320)), hasLength(1));
      expect(g.filter(frame(0, 320)), hasLength(1));
      expect(g.filter(frame(0, 320)), isEmpty);
    });

    test('estimated duration divides by channels (stereo 640 samples = 20ms)', () {
      final g = gate(frameDuration: null, hangover: const Duration(milliseconds: 40));
      expect(g.filter(frame(8000, 640, channels: 2)), hasLength(1));
      // If channels were ignored this would be 40ms in one chunk and close.
      expect(g.filter(frame(0, 640, channels: 2)), hasLength(1));
      expect(g.filter(frame(0, 640, channels: 2)), hasLength(1));
      expect(g.filter(frame(0, 640, channels: 2)), isEmpty);
    });

    test('estimated duration respects different sampleRate', () {
      // 160 samples @8000 = 20ms.
      final g = gate(frameDuration: null, hangover: const Duration(milliseconds: 40));
      expect(g.filter(frame(8000, 160, sampleRate: 8000)), hasLength(1));
      expect(g.filter(frame(0, 160, sampleRate: 8000)), hasLength(1));
      expect(g.filter(frame(0, 160, sampleRate: 8000)), hasLength(1));
      expect(g.filter(frame(0, 160, sampleRate: 8000)), isEmpty);
    });

    test('zero-rate chunks do not grow pre-roll trim (duration zero kept)', () {
      final g = gate(frameDuration: null, preRoll: const Duration(milliseconds: 20));
      final silents = <MicChunk>[
        for (var i = 0; i < 3; i++) frame(0, 320, sampleRate: 0),
      ];
      for (final s in silents) {
        expect(g.filter(s), isEmpty);
      }
      final speech = frame(8000, 320, sampleRate: 0);
      final out = g.filter(speech);
      // Zero duration: _trimPreRoll never exceeds preRoll, all kept.
      expect(out.length, 4);
      expect(out.last, same(speech));
    });
  });

  group('exact threshold boundaries', () {
    test('entry is >= : RMS exactly at entryLevel starts speech', () {
      final g = gate(entry: 0.5, exit: 0.25);
      expect(g.filter(frame(16384, 100)), hasLength(1)); // 0.5 exactly
    });

    test('one LSB below entry is gated from silence', () {
      final g = gate(entry: 0.5, exit: 0.25);
      expect(g.filter(frame(16383, 100)), isEmpty);
    });

    test('exit is >= : RMS exactly at exitLevel renews hangover', () {
      final g = gate(
          entry: 0.5,
          exit: 0.25,
          hangover: const Duration(milliseconds: 40));
      expect(g.filter(frame(16384, 100)), hasLength(1));
      expect(g.filter(frame(0, 100)), hasLength(1)); // 20ms silence
      expect(g.filter(frame(8192, 100)), hasLength(1)); // exactly 0.25 renews
      expect(g.filter(frame(0, 100)), hasLength(1)); // 20ms
      expect(g.filter(frame(0, 100)), hasLength(1)); // 40ms, not >
      expect(g.filter(frame(0, 100)), isEmpty); // 60ms > 40ms closes
    });

    test('one LSB below exit counts toward hangover', () {
      final g = gate(
          entry: 0.5,
          exit: 0.25,
          hangover: const Duration(milliseconds: 40));
      expect(g.filter(frame(16384, 100)), hasLength(1));
      expect(g.filter(frame(8191, 100)), hasLength(1)); // counts 20ms
      expect(g.filter(frame(8191, 100)), hasLength(1)); // 40ms
      expect(g.filter(frame(8191, 100)), isEmpty); // 60ms closes
    });

    test('hangover equality passes, hangover+epsilon closes (fixed duration)', () {
      final g = gate(hangover: const Duration(milliseconds: 400));
      expect(g.filter(frame(8000, 320)), hasLength(1));
      for (var i = 0; i < 20; i++) {
        expect(g.filter(frame(0, 320)), hasLength(1));
      }
      expect(g.filter(frame(0, 320)), isEmpty);
    });

    test('zero hangover: first silent frame (20ms) closes immediately', () {
      final g = gate(hangover: Duration.zero);
      expect(g.filter(frame(8000, 320)), hasLength(1));
      expect(g.filter(frame(0, 320)), isEmpty);
    });

    test('pre-roll equality keeps exactly preRoll worth, next onset flushes once', () {
      final g = gate(); // 80ms preRoll, 20ms frames
      final silents = <MicChunk>[for (var i = 0; i < 4; i++) frame(0, 320)];
      for (final s in silents) {
        expect(g.filter(s), isEmpty);
      }
      final speech = frame(8000, 320);
      final out = g.filter(speech);
      expect(out.length, 5); // 4*20=80ms exactly retained + speech
      expect(out.sublist(0, 4), silents);
      expect(out.last, same(speech));
      // Buffer cleared: next speech chunk is not re-flushed.
      final next = frame(8000, 320);
      expect(g.filter(next), <MicChunk>[next]);
    });

    test('pre-roll keeps at least one chunk even if it exceeds preRoll', () {
      final g = gate(preRoll: Duration.zero);
      final s1 = frame(0, 320);
      final s2 = frame(0, 320);
      expect(g.filter(s1), isEmpty);
      expect(g.filter(s2), isEmpty);
      final speech = frame(8000, 320);
      // Loop condition length > 1 retains the most recent chunk.
      expect(g.filter(speech), <MicChunk>[s2, speech]);
    });

    test('empty/odd chunk gated as silence, then flushed as pre-roll on onset', () {
      final g = gate();
      final empty = chunk(<int>[]);
      expect(g.filter(empty), isEmpty);
      final speech = frame(8000, 320);
      expect(g.filter(speech), <MicChunk>[empty, speech]);
    });

    test('returning same chunk objects (identity preserved through gate)', () {
      final g = gate();
      final s = frame(0, 320);
      g.filter(s);
      final speech = frame(8000, 320);
      final out = g.filter(speech);
      expect(out[0], same(s));
      expect(out[1], same(speech));
    });
  });

  group('frameDuration overrides bad sampleRate', () {
    test('with fixed frameDuration, zero sampleRate still advances hangover', () {
      final g = gate(hangover: const Duration(milliseconds: 40));
      expect(g.filter(frame(8000, 320, sampleRate: 0)), hasLength(1));
      expect(g.filter(frame(0, 320, sampleRate: 0)), hasLength(1));
      expect(g.filter(frame(0, 320, sampleRate: 0)), hasLength(1));
      expect(g.filter(frame(0, 320, sampleRate: 0)), isEmpty);
    });
  });

  group('reset and disabled', () {
    test('reset during speech requires entry again (below-entry gated)', () {
      final g = gate();
      expect(g.filter(frame(1000, 320)), isEmpty); // below entry 0.05 (buffered as pre-roll)
      expect(g.filter(frame(8000, 320)), hasLength(2)); // pre-roll + speech
      g.reset();
      // 1000 (~0.031) would pass as exit-level speech, but not entry.
      expect(g.filter(frame(1000, 320)), isEmpty);
      expect(g.filter(frame(8000, 320)), hasLength(2)); // pre-roll + speech
    });

    test('reset is idempotent on fresh gate', () {
      final g = gate()..reset()..reset();
      expect(g.filter(frame(8000, 320)), hasLength(1));
    });

    test('disabled gate passes empty and zero-rate chunks untouched', () {
      final g = VadGate.disabled();
      expect(g.enabled, isFalse);
      final empty = chunk(<int>[], sampleRate: 0);
      expect(g.filter(empty), <MicChunk>[empty]);
      expect(g.filter(frame(0, 320, sampleRate: -5)), hasLength(1));
    });

    test('enabled reflects finite entryLevel only', () {
      expect(gate().enabled, isTrue);
      expect(VadGate(entryLevel: double.infinity, exitLevel: 0).enabled, isFalse);
    });
  });

  group('fromSettings boundaries', () {
    test('threshold exactly 1 maps entry 0.1 / exit 1/30', () {
      final g = VadGate.fromSettings(<String, dynamic>{'vadThreshold': 1});
      expect(g.entryLevel, closeTo(0.1, 1e-12));
      expect(g.exitLevel, closeTo(0.1 / 3, 1e-12));
    });

    test('threshold just above 1 and just below/at 0 disable', () {
      expect(VadGate.fromSettings(<String, dynamic>{'vadThreshold': 1.0001}).enabled, isFalse);
      expect(VadGate.fromSettings(<String, dynamic>{'vadThreshold': -0.1}).enabled, isFalse);
      expect(VadGate.fromSettings(<String, dynamic>{'vadThreshold': 0.0}).enabled, isFalse);
    });

    test('missing detectionMode still maps numeric threshold', () {
      final g = VadGate.fromSettings(<String, dynamic>{'vadThreshold': 0.6});
      expect(g.enabled, isTrue);
      expect(g.entryLevel, closeTo(0.06, 1e-12));
    });

    test('integer threshold 1 accepted as num', () {
      expect(VadGate.fromSettings(<String, dynamic>{'vadThreshold': 1}).enabled, isTrue);
    });

    test('constants match TS config values', () {
      expect(kVadHangover, const Duration(milliseconds: 400));
      expect(kVadPreRoll, const Duration(milliseconds: 80));
      final g = VadGate(entryLevel: 0.05, exitLevel: 0.02);
      expect(g.hangover, kVadHangover);
      expect(g.preRoll, kVadPreRoll);
      expect(g.frameDuration, isNull);
    });
  });
}

double sqrtHalfQuarter() {
  // sqrt((0.5^2 + 0.5^2 + 0 + 0) / 4)
  return 0.3535533905932738;
}
