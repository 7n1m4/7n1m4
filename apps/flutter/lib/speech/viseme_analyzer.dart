// SPDX-License-Identifier: MIT
import 'dart:math' as math;
import 'dart:typed_data';

import 'pcm_source.dart';

double _unit(double value) => value.isFinite ? value.clamp(0.0, 1.0) : 0.0;

/// Bounded VRM/MMD mouth weights; independent from the scalar RMS envelope.
class VisemeWeights {
  VisemeWeights({
    double aa = 0,
    double ih = 0,
    double ou = 0,
    double ee = 0,
    double oh = 0,
  }) : aa = _unit(aa),
       ih = _unit(ih),
       ou = _unit(ou),
       ee = _unit(ee),
       oh = _unit(oh);

  const VisemeWeights._zero() : aa = 0, ih = 0, ou = 0, ee = 0, oh = 0;
  static const zero = VisemeWeights._zero();
  final double aa, ih, ou, ee, oh;
  double get maxWeight =>
      math.max(aa, math.max(ih, math.max(ou, math.max(ee, oh))));
  Map<String, dynamic> toJson() => {
    'aa': aa,
    'ih': ih,
    'ou': ou,
    'ee': ee,
    'oh': oh,
  };
  factory VisemeWeights.fromJson(Map<String, dynamic> json) => VisemeWeights(
    aa: (json['aa'] as num?)?.toDouble() ?? 0,
    ih: (json['ih'] as num?)?.toDouble() ?? 0,
    ou: (json['ou'] as num?)?.toDouble() ?? 0,
    ee: (json['ee'] as num?)?.toDouble() ?? 0,
    oh: (json['oh'] as num?)?.toDouble() ?? 0,
  );
}

/// The fork's AEIOUS projection, top-two gate and exponential frame driver.
class VisemeDriver {
  static const _keys = ['A', 'E', 'I', 'O', 'U'];
  final _state = Float64List(5);
  final _projected = Float64List(5);
  int lastActiveMs = 0;

  VisemeWeights update({
    required Map<String, double> rawWeights,
    required double volume,
    required int nowMs,
    required double dtSeconds,
  }) {
    final amp = math
        .pow(math.min(volume.isFinite ? math.max(0, volume) * 0.9 : 0, 1), 0.7)
        .toDouble();
    final projected = _projected;
    for (var i = 0; i < 5; i++) {
      projected[i] = _unit(rawWeights[_keys[i]] ?? 0) * amp;
    }
    projected[2] = math.max(projected[2], _unit(rawWeights['S'] ?? 0) * amp);
    var winner = 0;
    var runner = 0;
    var strongest = double.negativeInfinity;
    var second = double.negativeInfinity;
    for (var i = 0; i < 5; i++) {
      final value = projected[i];
      if (value > strongest) {
        second = strongest;
        runner = winner;
        strongest = value;
        winner = i;
      } else if (value > second) {
        second = value;
        runner = i;
      }
    }
    var silent = amp < 0.04 || strongest < 0.05;
    if (!silent) lastActiveMs = nowMs;
    if (nowMs - lastActiveMs > 160) silent = true;
    final dt = dtSeconds.isFinite ? math.max(0, dtSeconds) : 0.0;
    for (var i = 0; i < 5; i++) {
      final target = silent
          ? 0.0
          : i == winner
          ? math.min(0.7, strongest)
          : i == runner
          ? math.min(0.35, second * 0.6)
          : 0.0;
      final alpha = 1 - math.exp(-(target > _state[i] ? 50 : 30) * dt);
      _state[i] += (target - _state[i]) * alpha;
    }
    double out(int i) => _state[i] <= 0.01 ? 0 : _state[i] * 0.7;
    return VisemeWeights(
      aa: out(0),
      ee: out(1),
      ih: out(2),
      oh: out(3),
      ou: out(4),
    );
  }

  void reset() {
    _state.fillRange(0, 5, 0);
    lastActiveMs = 0;
  }
}

class SpectralVisemeFrame {
  const SpectralVisemeFrame(this.volume, this.rawWeights);
  final double volume;
  final Map<String, double> rawWeights;
}

/// Hann-windowed Goertzel spectrum matched against broad F1/F2 bands.
/// Frequencies are expressed in Hz, not bins, so source sample rates need no
/// resampling. Sibilance is measured separately above 4 kHz, never from RMS.
class SpectralVisemeAnalyzer {
  SpectralVisemeAnalyzer({required this.sampleRate});
  final int sampleRate;

  /// A source must represent both formants of at least one vowel before the
  /// spectral sink can replace legacy RMS-only mouth opening.
  bool get canResolveVowels =>
      _formants.values.any((pair) => pair[1] < sampleRate / 2);
  static const _formants = {
    'A': [800.0, 1200.0],
    'E': [500.0, 2000.0],
    'I': [300.0, 2500.0],
    'O': [500.0, 800.0],
    'U': [300.0, 700.0],
  };
  Float64List _hann = Float64List(0);
  Float64List _window = Float64List(0);
  final _f1 = Float64List(5);
  final _f2 = Float64List(5);

  SpectralVisemeFrame analyzePcm16(Int16List pcm) =>
      _analyze(pcm, scale: 1 / 32768);

  SpectralVisemeFrame analyze(List<double> pcm, {int? count}) =>
      _analyze(pcm, count: count);

  SpectralVisemeFrame _analyze(List<num> pcm, {int? count, double scale = 1}) {
    final n = count ?? pcm.length;
    final raw = <String, double>{
      'A': 0,
      'E': 0,
      'I': 0,
      'O': 0,
      'U': 0,
      'S': 0,
    };
    if (n == 0 || sampleRate <= 0) return SpectralVisemeFrame(0, raw);
    var sum = 0.0;
    var squares = 0.0;
    for (var i = 0; i < n; i++) {
      final value = pcm[i] * scale;
      sum += value;
      squares += value * value;
    }
    final volume = math.min(1.0, math.sqrt(squares / n));
    final mean = sum / n;
    if (_hann.length != n) {
      _hann = Float64List.fromList(
        List<double>.generate(
          n,
          (i) => n == 1 ? 1 : 0.5 * (1 - math.cos(2 * math.pi * i / (n - 1))),
        ),
      );
      _window = Float64List(n);
    }
    for (var i = 0; i < n; i++) {
      _window[i] = (pcm[i] * scale - mean) * _hann[i];
    }
    var total = 0.0;
    var high = 0.0;
    final f1 = _f1..fillRange(0, 5, 0);
    final f2 = _f2..fillRange(0, 5, 0);
    final step = math.max(40.0, sampleRate / n);
    for (
      var frequency = step;
      frequency < math.min(7500.0, sampleRate / 2);
      frequency += step
    ) {
      final coefficient = 2 * math.cos(2 * math.pi * frequency / sampleRate);
      var previous = 0.0;
      var before = 0.0;
      for (var i = 0; i < n; i++) {
        final next = _window[i] + coefficient * previous - before;
        before = previous;
        previous = next;
      }
      final energy = math.max(
        0.0,
        previous * previous + before * before - coefficient * previous * before,
      );
      total += energy;
      if (frequency >= 4000) high += energy;
      var index = 0;
      for (final bands in _formants.values) {
        final d1 = (frequency - bands[0]) / 100;
        final d2 = (frequency - bands[1]) / 150;
        f1[index] += energy * math.exp(-0.5 * d1 * d1);
        f2[index] += energy * math.exp(-0.5 * d2 * d2);
        index++;
      }
    }
    if (total < 1e-10) return SpectralVisemeFrame(volume, raw);
    raw['S'] = high / total;
    var scoreSum = 0.0;
    var index = 0;
    for (final vowel in _formants.keys) {
      // A formant above Nyquist cannot be evidence for a vowel. Do not
      // normalize the tiny Gaussian tails of an unobservable pair.
      final score = _formants[vowel]![1] >= sampleRate / 2
          ? 0.0
          : math.sqrt(f1[index] * f2[index]);
      raw[vowel] = score;
      scoreSum += score;
      index++;
    }
    if (scoreSum > 1e-10) {
      for (final vowel in _formants.keys) {
        raw[vowel] = raw[vowel]! / scoreSum * (1 - raw['S']!);
      }
    }
    return SpectralVisemeFrame(volume, raw);
  }
}

class VisemeSample {
  const VisemeSample(this.level, this.visemes);
  final double level;
  final VisemeWeights? visemes;
}

/// Measures RMS and spectrum in one pass through the same played PCM source.
/// Interleaved channels are downmixed before analysis at the true frame rate.
class VisemeTap {
  VisemeTap({
    required this.source,
    required this.abort,
    required this.windowMs,
  });
  final PcmSource source;
  final AbortHandle abort;
  final int windowMs;
  int _generation = 0;

  Stream<VisemeSample> run() => _run(++_generation);

  Stream<VisemeSample> _run(int generation) async* {
    final channels = math.max(1, source.channels);
    final windowSize = math.max(
      1,
      source.sampleRate * math.max(windowMs, 5) ~/ 1000,
    );
    final mono = Float64List(windowSize);
    final analyzer = SpectralVisemeAnalyzer(sampleRate: source.sampleRate);
    final supportsVisemes = analyzer.canResolveVowels;
    final driver = VisemeDriver();
    var count = 0;
    var channel = 0;
    var mixed = 0.0;
    var squares = 0.0;
    var samples = 0;
    var elapsed = 0;
    VisemeSample measure() {
      final analysis = analyzer.analyze(mono, count: count);
      final level = math.min(1.0, math.sqrt(squares / samples));
      final dt = count / math.max(1, source.sampleRate);
      elapsed += count;
      final weights = driver.update(
        rawWeights: analysis.rawWeights,
        volume: level,
        nowMs: elapsed * 1000 ~/ math.max(1, source.sampleRate),
        dtSeconds: dt,
      );
      return VisemeSample(level, supportsVisemes ? weights : null);
    }

    await for (final value in source.open()) {
      if (generation != _generation) return;
      if (abort.isAborted) {
        count = channel = samples = 0;
        squares = mixed = 0;
        driver.reset();
        continue;
      }
      squares += value * value;
      samples++;
      mixed += value;
      channel++;
      if (channel < channels) continue;
      mono[count++] = mixed / channels;
      channel = 0;
      mixed = 0;
      if (count == windowSize) {
        yield measure();
        if (generation != _generation) return;
        count = samples = 0;
        squares = 0;
      }
    }
    if (generation != _generation || abort.isAborted) return;
    if (channel > 0) mono[count++] = mixed / channel;
    if (count > 0) yield measure();
  }
}
