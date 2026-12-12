// SPDX-License-Identifier: GPL-3.0-or-later
//
// Real microphone capture through the `record` plugin (16 kHz PCM16 mono
// stream). Fail-soft: permission denial or any plugin error surfaces as
// [RecordMicInput.micUnavailableReason] with an empty stream — never throws
// to the caller.

import 'dart:async';
import 'dart:typed_data';

import 'package:record/record.dart';

import 'mic_input.dart';

/// AudioRecorder surface used by [RecordMicInput], injectable so unit tests
/// never touch a platform channel.
abstract class MicRecorder {
  Future<bool> hasPermission({bool request = true});
  Future<Stream<Uint8List>> startStream(RecordConfig config);
  Future<void> stop();
  Future<void> dispose();
}

/// Production [MicRecorder] over package:record's [AudioRecorder].
class PluginMicRecorder implements MicRecorder {
  PluginMicRecorder([AudioRecorder? recorder])
    : _recorder = recorder ?? AudioRecorder();

  final AudioRecorder _recorder;

  @override
  Future<bool> hasPermission({bool request = true}) =>
      _recorder.hasPermission(request: request);

  @override
  Future<Stream<Uint8List>> startStream(RecordConfig config) =>
      _recorder.startStream(config);

  @override
  Future<void> stop() async {
    await _recorder.stop();
  }

  @override
  Future<void> dispose() => _recorder.dispose();
}

/// Read-only probe for a human-readable "why is the mic unavailable" reason.
/// [MicInput] itself stays transport-agnostic; controllers read the reason
/// through this interface only.
abstract class MicReasonProbe {
  String? get micUnavailableReason;
}

/// [MicInput] backed by the record plugin at 16 kHz PCM16 mono — the format
/// the Gemini Live relay expects (`audio/pcm;rate=16000`).
class RecordMicInput implements MicInput, MicReasonProbe {
  RecordMicInput([MicRecorder? recorder])
    : _recorder = recorder ?? PluginMicRecorder();

  final MicRecorder _recorder;

  String? _unavailableReason;

  @override
  String? get micUnavailableReason => _unavailableReason;

  bool _started = false;

  @override
  Stream<MicChunk> start() {
    if (_started) return const Stream<MicChunk>.empty();
    _started = true;
    return _startCapture();
  }

  Stream<MicChunk> _startCapture() async* {
    Stream<Uint8List> raw;
    try {
      if (!await _recorder.hasPermission()) {
        _unavailableReason = 'Microphone permission denied.';
        return;
      }
      _unavailableReason = null;
      raw = await _recorder.startStream(
        const RecordConfig(
          encoder: AudioEncoder.pcm16bits,
          sampleRate: 16000,
          numChannels: 1,
        ),
      );
    } on Object catch (e) {
      _unavailableReason = 'Microphone unavailable: $e';
      return;
    }
    await for (final bytes in raw) {
      if (bytes.isEmpty) continue;
      yield MicChunk(pcm16Bytes: bytes, sampleRate: 16000, channels: 1);
    }
  }

  @override
  Future<void> stop() async {
    _started = false;
    try {
      await _recorder.stop();
    } on Object {
      // Fail-soft: local capture is over either way.
    }
  }

  /// Release the underlying recorder. Terminal; call instead of [stop] when
  /// the owning session is discarded for good.
  Future<void> dispose() async {
    await stop();
    try {
      await _recorder.dispose();
    } on Object {
      // Fail-soft teardown.
    }
  }
}
