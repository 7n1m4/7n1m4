// SPDX-License-Identifier: MIT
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
  Future<List<InputDevice>> listInputDevices();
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
  Future<List<InputDevice>> listInputDevices() => _recorder.listInputDevices();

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

/// Safe even when the recorder's diagnostic contains paths or credentials.
const microphoneUnavailable =
    'Microphone unavailable: no device could be opened. Check permission and the selected device.';

/// Read-only probe for a human-readable "why is the mic unavailable" reason.
/// [MicInput] itself stays transport-agnostic; controllers read the reason
/// through this interface only.
abstract class MicReasonProbe {
  String? get micUnavailableReason;
}

/// [MicInput] backed by the record plugin at 16 kHz PCM16 mono.
class RecordMicInput implements MicInput, MicReasonProbe {
  RecordMicInput([MicRecorder? recorder])
    : _recorder = recorder ?? PluginMicRecorder();

  final MicRecorder _recorder;

  String? _unavailableReason;

  @override
  String? get micUnavailableReason => _unavailableReason;

  bool _started = false;
  int _generation = 0;
  Future<Stream<Uint8List>>? _opening;

  @override
  Stream<MicChunk> start({String deviceId = ''}) {
    if (_started) return const Stream<MicChunk>.empty();
    _started = true;
    _unavailableReason = null;
    return _startCapture(++_generation, deviceId);
  }

  Stream<MicChunk> _startCapture(int generation, String deviceId) async* {
    Stream<Uint8List> raw;
    try {
      if (generation != _generation) return;
      final granted = await _recorder.hasPermission();
      if (generation != _generation) return;
      if (!granted) {
        _unavailableReason = 'Microphone permission denied.';
        return;
      }
      InputDevice? device;
      if (deviceId.isNotEmpty) {
        final inputs = await _recorder.listInputDevices();
        if (generation != _generation) return;
        device = inputs.where((input) => input.id == deviceId).singleOrNull;
        if (device == null) {
          _unavailableReason = 'The selected microphone is unavailable or ambiguous.';
          return;
        }
      }
      final opening = _opening = _recorder.startStream(
        RecordConfig(
          device: device,
          encoder: AudioEncoder.pcm16bits,
          sampleRate: 16000,
          numChannels: 1,
        ),
      );
      raw = await opening;
      if (generation != _generation) return;
    } on Object {
      if (generation == _generation) _unavailableReason = microphoneUnavailable;
      return;
    } finally {
      if (generation == _generation) _opening = null;
    }
    // Forward cancellation directly to the raw subscription. An await-for
    // loop could otherwise wait forever for another event if stop throws
    // without closing an idle device stream.
    yield* raw
        .takeWhile((_) => generation == _generation)
        .where((bytes) => bytes.isNotEmpty)
        .map((bytes) => MicChunk(pcm16Bytes: bytes, sampleRate: 16000));
  }

  @override
  Future<void> stop() async {
    if (!_started) return;
    _started = false;
    final generation = ++_generation;
    final opening = _opening;
    _opening = null;
    if (opening != null) {
      try {
        await opening;
      } on Object {
        // A failed stream start did not acquire a recorder.
        return;
      }
    }
    try {
      await _recorder.stop();
    } on Object {
      // Teardown stays fail-soft, but Finish must not mistake failure for
      // a clean release and upload this recording. Preserve an earlier fault.
      if (generation == _generation) {
        _unavailableReason ??= 'Could not stop microphone capture.';
      }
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
