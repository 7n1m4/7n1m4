// SPDX-License-Identifier: GPL-3.0-or-later

// Real audio OUTPUT for client-local speech. The TTS engines
// (`TtsEngine`/`WavPcmSource`, see pcm_source.dart and wav_pcm_source.dart)
// produce interleaved PCM samples in `[-1, 1]`; this player turns that PCM
// into a RIFF/WAVE `BytesSource` and plays it through `audioplayers`. It is the
// output half of the lip-sync path: the tap measures the same PCM for the
// renderer, this plays it for the user. No fabricated audio, no daemon state.

import 'dart:async';
import 'dart:typed_data';

import 'package:audioplayers/audioplayers.dart';

/// Plays interleaved signed 16-bit PCM (little-endian) through the platform
/// audio device.
///
/// One player serializes playback: a new [play] implicitly [stop]s the current
/// utterance so a queued turn never overlaps the previous one. [stop] is safe
/// to call at any time, including before the first [play].
class PcmPlayer {
  PcmPlayer({AudioPlayer? player}) : _player = player ?? AudioPlayer();

  final AudioPlayer _player;
  Future<void>? _inFlight;

  /// Play [pcm16Bytes] as mono 16-bit PCM at [sampleRate].
  ///
  /// The bytes are wrapped in a RIFF/WAVE container so `audioplayers` can
  /// decode them without a codec dependency. A non-positive sample rate or an
  /// empty buffer is a programming error and throws [ArgumentError] rather than
  /// playing silence.
  Future<void> play(Uint8List pcm16Bytes, {int sampleRate = 24000}) {
    if (sampleRate <= 0) {
      throw ArgumentError.value(sampleRate, 'sampleRate', 'must be positive');
    }
    if (pcm16Bytes.isEmpty) {
      throw ArgumentError('pcm16Bytes must not be empty');
    }
    return _inFlight = _run(_wavBytes(pcm16Bytes, sampleRate));
  }

  /// Stop playback immediately. Never throws; safe before the first play.
  Future<void> stop() async {
    final pending = _inFlight;
    _inFlight = null;
    try {
      await _player.stop();
    } on Object {
      // A platform audio failure on stop must not mask the caller's flow.
    }
    await pending;
  }

  Future<void> _run(Uint8List wav) async {
    try {
      await _player.stop();
      await _player.play(BytesSource(wav));
    } on Object {
      // Playback is best-effort output; a device error is reported by
      // audioplayers but must not abort the caller's synthesis flow.
    }
  }

  /// Release the underlying platform player.
  Future<void> dispose() => _player.dispose();

  /// Wrap signed 16-bit little-endian PCM in a minimal mono RIFF/WAVE header.
  static Uint8List _wavBytes(Uint8List pcm, int sampleRate) {
    const headerBytes = 44;
    const channels = 1;
    const bitsPerSample = 16;
    final byteRate = sampleRate * channels * bitsPerSample ~/ 8;
    const blockAlign = channels * bitsPerSample ~/ 8;
    final out = Uint8List(headerBytes + pcm.length);
    final view = ByteData.sublistView(out);
    var o = 0;
    void ascii(String s) {
      for (final c in s.codeUnits) {
        out[o++] = c;
      }
    }

    void u16(int v) {
      view.setUint16(o, v, Endian.little);
      o += 2;
    }

    void u32(int v) {
      view.setUint32(o, v, Endian.little);
      o += 4;
    }

    ascii('RIFF');
    u32(out.length - 8);
    ascii('WAVE');
    ascii('fmt ');
    u32(16);
    u16(1); // PCM
    u16(channels);
    u32(sampleRate);
    u32(byteRate);
    u16(blockAlign);
    u16(bitsPerSample);
    ascii('data');
    u32(pcm.length);
    out.setRange(headerBytes, out.length, pcm);
    return out;
  }
}
