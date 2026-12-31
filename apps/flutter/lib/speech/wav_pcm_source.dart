// SPDX-License-Identifier: MIT

// RIFF/WAVE reader for local Piper synthesis and speech playback.

import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'pcm_source.dart';

// A borrowed view used only while building the caller's output buffer.
typedef _Wave = ({
  int sampleRate,
  int channels,
  int sampleCount,
  double Function(int index) read,
});

/// Minimal PCM WAVE reader: 8/16/24/32-bit integer PCM and 32/64-bit float.
class WavPcmSource implements PcmSource {
  WavPcmSource._(this.sampleRate, this.channels, this._samples);

  /// Parse a complete WAVE file held in memory.
  factory WavPcmSource.fromBytes(Uint8List bytes) {
    final wave = _parse(bytes);
    if (wave == null) throw const FormatException('not a RIFF/WAVE file');
    final samples = Float64List(wave.sampleCount);
    final read = wave.read;
    for (var i = 0; i < samples.length; i++) {
      samples[i] = read(i);
    }
    return WavPcmSource._(wave.sampleRate, wave.channels, samples);
  }

  // Only a missing signature permits the raw PCM fallback in forPlayback.
  static _Wave? _parse(Uint8List bytes) {
    if (bytes.length < 12) return null;
    final view = ByteData.sublistView(bytes);
    if (view.getUint32(0) != 0x52494646 || // RIFF
        view.getUint32(8) != 0x57415645) {
      // WAVE
      return null;
    }
    int? audioFormat;
    int? channels;
    int? sampleRate;
    int? bitsPerSample;
    ByteData? data;

    var offset = 12;
    while (offset + 8 <= bytes.length) {
      final id = view.getUint32(offset);
      final length = view.getUint32(offset + 4, Endian.little);
      final start = offset + 8;
      if (start + length > bytes.length) {
        throw const FormatException('truncated WAVE chunk');
      }
      switch (id) {
        case 0x666D7420: // fmt (with trailing space)
          if (length < 16) throw const FormatException('short WAVE fmt chunk');
          audioFormat = view.getUint16(start, Endian.little);
          channels = view.getUint16(start + 2, Endian.little);
          sampleRate = view.getUint32(start + 4, Endian.little);
          bitsPerSample = view.getUint16(start + 14, Endian.little);
        case 0x64617461: // data
          data = ByteData.sublistView(bytes, start, start + length);
      }
      // Chunks are word-aligned; odd-length chunks carry a pad byte.
      offset = start + length + (length.isOdd ? 1 : 0);
      if (data != null && audioFormat != null) break;
    }

    if (audioFormat == null ||
        channels == null ||
        channels == 0 ||
        sampleRate == null ||
        sampleRate == 0 ||
        bitsPerSample == null ||
        data == null) {
      throw const FormatException('WAVE missing fmt/data chunk');
    }

    // Select the decoder once. Only complete samples count, and playback can
    // read channel zero directly without materializing the other channels.
    final payload = data;
    final double Function(int) read = switch ((audioFormat, bitsPerSample)) {
      (1, 8) => (i) => (payload.getUint8(i) - 128) / 128.0,
      (1, 16) => (i) => payload.getInt16(i * 2, Endian.little) / 32768.0,
      (1, 24) => (i) {
        final at = i * 3;
        final low = payload.getUint16(at, Endian.little);
        final high = payload.getUint8(at + 2);
        return (low | (high << 16)).toSigned(24) / 8388608.0;
      },
      (1, 32) => (i) => payload.getInt32(i * 4, Endian.little) / 2147483648.0,
      (3, 32) => (i) => payload.getFloat32(i * 4, Endian.little),
      (3, 64) => (i) => payload.getFloat64(i * 8, Endian.little),
      _ => throw FormatException(
        'unsupported WAVE format: format=$audioFormat bits=$bitsPerSample',
      ),
    };
    return (
      sampleRate: sampleRate,
      channels: channels,
      sampleCount: payload.lengthInBytes ~/ (bitsPerSample ~/ 8),
      read: read,
    );
  }

  /// Daemon audio is a WAVE container or raw mono PCM16 at 24 kHz.
  /// The mono output device receives channel zero of each complete frame.
  static (Uint8List, int) forPlayback(Uint8List bytes) {
    final wave = _parse(bytes);
    if (wave == null) return (bytes, 24000);
    final frames = wave.sampleCount ~/ wave.channels;
    final pcm = Uint8List(frames * 2);
    final output = ByteData.sublistView(pcm);
    final read = wave.read;
    for (var frame = 0; frame < frames; frame++) {
      final sample = read(frame * wave.channels);
      final value = (sample * 32768).clamp(-32768, 32767).round();
      output.setInt16(frame * 2, value, Endian.little);
    }
    return (pcm, wave.sampleRate);
  }

  /// Read a WAVE file from disk.
  static Future<WavPcmSource> fromFile(String path) async =>
      WavPcmSource.fromBytes(await File(path).readAsBytes());

  @override
  final int sampleRate;

  @override
  final int channels;

  final Float64List _samples;

  @override
  Stream<double> open() => Stream<double>.fromIterable(_samples);
}
