// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import '../../daemon_client/daemon_client.dart';
import '../../speech/mic_input.dart';
import '../../speech/record_mic_input.dart';
import 'vad_gate.dart';

enum DictationPhase { idle, preparing, consent, opening, recording, transcribing }

const _reviewUnavailable =
    'Cannot verify the transcription account. Check Hearing and update the host before recording.';

String _transcriptionError(DaemonClientException error, {required bool local}) {
  if (error.code == 'rpc_actions_disabled') {
    return 'Transcription actions are disabled. Check the host permissions.';
  }
  if (error.kind == DaemonFailureKind.protocol && error.code == 'transcription_frame_too_large') {
    return 'Transcription exceeds the 1 MiB request limit. Shorten the recording or model name.';
  }
  return switch (error.kind) {
    DaemonFailureKind.timeout => 'Transcription timed out. Try a shorter recording.',
    DaemonFailureKind.notConnected || DaemonFailureKind.transport || DaemonFailureKind.auth =>
      'Connection lost. Reconnect before recording again.',
    _ => local
        ? 'Transcription failed. Check the local Whisper model in Hearing.'
        : 'Transcription failed. Review the account in Hearing and record again.',
  };
}

/// One explicit grant covers one bounded recording, never a subsequent take.
/// Nothing leaves the microphone until Finish or the recording limit.
class DictationController {
  DictationController({required this.client, required this.onChanged, MicInput? mic})
      : _mic = mic,
        _ownsMic = mic == null;

  static const _rate = 16000;
  // 24 s of continuous mono PCM16 produces 1,024,000 base64 bytes, leaving
  // room for ordinary routing metadata in the channel's 1 MiB frame.
  static const _seconds = 24;
  static const _limit = Duration(seconds: _seconds);
  static const _maxBytes = _rate * 2 * _seconds;

  final DaemonClient client;
  final VoidCallback onChanged;
  final bool _ownsMic;
  MicInput? _mic;
  StreamSubscription<MicChunk>? _input;
  StreamSubscription<DaemonStatus>? _connection;
  VoidCallback? _unsubscribe;
  AppLifecycleListener? _lifecycle;
  Timer? _deadline;
  Future<bool>? _release;
  int _generation = 0;
  bool _disposed = false;
  DictationPhase _phase = DictationPhase.idle;
  String? _error;
  String _provider = '';
  DictationAccount? _account;
  String _inputId = '';
  String? _model;
  VadGate? _gate;
  final _audio = BytesBuilder(copy: false);
  int _received = 0;
  ValueChanged<String>? _onResult;

  DictationPhase get phase => _phase;
  bool get active => phase != DictationPhase.idle;
  bool get recording => phase == DictationPhase.recording;
  String? get error => _error;

  Future<void> request(ValueChanged<String> onResult) async {
    if (_disposed || active) return;
    final generation = ++_generation;
    _phase = DictationPhase.preparing;
    _error = null;
    _onResult = onResult;
    _lifecycle = AppLifecycleListener(onHide: cancel, onPause: cancel);
    _unsubscribe = client.onEvent((event) {
      if (generation == _generation &&
          event.topic == EventTopic.settingsChanged &&
          (event.data['section'] == 'hearing' || event.data['section'] == 'audio-device')) {
        cancel();
      }
    });
    _connection = client.statusStream.listen((status) {
      if (generation == _generation && !status.isConnected) cancel();
    });
    onChanged();
    try {
      final settings = await client.settingsGet('hearing');
      if (generation != _generation) return;
      final id = settings['activeProvider'];
      _provider = id is String ? id : '';
      if (_provider.trim() == 'whisper-local') _provider = 'whisper-local';
      final model = settings['activeModel'];
      final custom = model is String && model.trim() == 'custom';
      final selected = custom ? settings['activeCustomModel'] : model;
      _model = selected is String ? selected.trim() : null;
      final error = transcriptionSelectionError(_provider, _model);
      if (error != null) {
        _end(error);
        return;
      }
      if (custom && (_model == null || _model!.isEmpty)) {
        _end('Enter a custom transcription model in Hearing.');
        return;
      }
      final device = await client.settingsGet('audio-device');
      if (generation != _generation) return;
      if (device['inputEnabled'] != true) {
        _end('Enable microphone input in Audio device before recording.');
        return;
      }
      final selectedInput = device['selectedInputDevice'];
      if (device.containsKey('selectedInputDevice') &&
          (selectedInput is! String || !isSafeDictationLabel(selectedInput))) {
        _end('Choose a valid microphone in Audio device.');
        return;
      }
      _inputId = selectedInput as String? ?? '';
      if (_provider != 'whisper-local') {
        try {
          final account = await client.reviewDictationAccount(_provider);
          if (generation != _generation) return;
          _account = account;
        } on DaemonClientException {
          if (generation == _generation) _end(_reviewUnavailable);
          return;
        }
      }
      _gate = VadGate.fromSettings(settings);
      // Never let the previous recorder's asynchronous stop close this take.
      await _release;
      if (generation != _generation) return;
      _phase = DictationPhase.consent;
      onChanged();
    } on DaemonClientException {
      if (generation == _generation) _end('Could not read microphone settings.');
    }
  }

  void allow() {
    if (phase != DictationPhase.consent) return;
    final generation = _generation;
    _phase = DictationPhase.opening;
    onChanged();
    try {
      final mic = _mic ??= RecordMicInput();
      if (_inputId.isNotEmpty && mic is! RecordMicInput) {
        _end('The selected microphone is unavailable.');
        return;
      }
      _deadline = Timer(_limit, () {
        if (generation != _generation) return;
        if (recording) {
          unawaited(finish());
        } else {
          _end('No microphone audio received.');
        }
      });
      final stream = mic is RecordMicInput ? mic.start(deviceId: _inputId) : mic.start();
      bool capturing() => generation == _generation && _deadline != null;
      _input = stream.listen(
        (chunk) {
          if (capturing()) _receive(chunk);
        },
        onError: (Object _) {
          if (capturing()) _end('Microphone capture failed.');
        },
        onDone: () {
          if (!capturing()) return;
          _input = null;
          final reason = mic is MicReasonProbe
              ? (mic as MicReasonProbe).micUnavailableReason
              : null;
          // A plugin diagnostic may contain device paths or credentials.
          _end(switch (reason) {
            'Microphone permission denied.' => 'Microphone permission denied.',
            'Permission denied for microphone' => 'Permission denied for microphone',
            'The selected microphone is unavailable or ambiguous.' =>
              'The selected microphone is unavailable or ambiguous.',
            null => 'Microphone capture ended unexpectedly.',
            _ => microphoneUnavailable,
          });
        },
      );
    } on Object {
      _end(microphoneUnavailable);
    }
  }

  void _receive(MicChunk chunk) {
    final bytes = chunk.pcm16Bytes;
    if (bytes.isEmpty) return;
    if (chunk.sampleRate != _rate || chunk.channels != 1 || bytes.length.isOdd) {
      _end('The microphone must provide 16 kHz mono PCM16 audio.');
      return;
    }
    // Count input, not just speech: even an entirely silent stream is bounded.
    final remaining = _maxBytes - _received;
    final bounded = bytes.length <= remaining
        ? chunk
        : MicChunk(
            pcm16Bytes: Uint8List.sublistView(bytes, 0, remaining),
            sampleRate: _rate,
          );
    _received += bounded.pcm16Bytes.length;
    for (final frame in _gate!.filter(bounded)) {
      _audio.add(frame.pcm16Bytes);
    }
    if (!recording) {
      _phase = DictationPhase.recording;
      onChanged();
    }
    if (_received == _maxBytes) unawaited(finish());
  }

  Future<void> finish() async {
    if (!recording) return;
    final generation = _generation;
    _phase = DictationPhase.transcribing;
    onChanged();
    final released = await _stopCapture();
    if (generation != _generation) return;
    if (!released) {
      _end('Could not stop microphone capture. Check the device before recording again.');
      return;
    }
    if (_audio.isEmpty) {
      _end('No speech detected.');
      return;
    }
    try {
      final text = await client.sttTranscribe(
        audio: base64Encode(_audio.takeBytes()),
        sampleRate: _rate,
        providerId: _provider,
        expectedProviderId: _account?.selector,
        expectedUpdatedAt: _account?.updatedAt,
        model: _model?.isEmpty == true ? null : _model,
      );
      if (generation != _generation) return;
      if (text.trim().isEmpty) {
        _end('No speech detected.');
        return;
      }
      final deliver = _onResult;
      _end(null);
      deliver?.call(text);
    } on DaemonClientException catch (error) {
      if (generation == _generation) {
        _end(_transcriptionError(error, local: _provider == 'whisper-local'));
      }
    }
  }

  Future<bool> _stopCapture() {
    _deadline?.cancel();
    _deadline = null;
    final input = _input;
    _input = null;
    return _release = _releaseMic(input);
  }

  Future<bool> _releaseMic(StreamSubscription<MicChunk>? input) async {
    // Revoke permission synchronously even if cancelling an async* stream
    // waits on the platform's pending permission result.
    try {
      // Either plugin method may throw before returning a Future. Each must
      // still run even when its counterpart fails synchronously.
      final mic = _mic;
      await Future.wait<void>([
        if (mic != null) Future<void>.sync(mic.stop),
        if (input != null) Future<void>.sync(input.cancel),
      ]);
      // RecordMicInput reports physical stop failures without throwing from
      // discard or disposal. Never surface arbitrary plugin text here.
      return mic is! MicReasonProbe || (mic as MicReasonProbe).micUnavailableReason == null;
    } on Object {
      // A Finish must not upload when the device could not be stopped.
      return false;
    }
  }

  void cancel() {
    if (active) _end(null);
  }

  void _end(String? error) {
    ++_generation;
    _unsubscribe?.call();
    _unsubscribe = null;
    _lifecycle?.dispose();
    _lifecycle = null;
    unawaited(_connection?.cancel());
    _connection = null;
    if (_deadline != null) unawaited(_stopCapture());
    _gate = null;
    _provider = '';
    _account = null;
    _inputId = '';
    _model = null;
    _audio.clear();
    _received = 0;
    _onResult = null;
    _phase = DictationPhase.idle;
    _error = error;
    if (!_disposed) onChanged();
  }

  Future<void> dispose() async {
    _disposed = true;
    cancel();
    await _release;
    if (_ownsMic && _mic != null) await (_mic as RecordMicInput).dispose();
  }
}

/// The same explicit, single-use microphone grant on both speech surfaces.
class DictationNotice extends StatelessWidget {
  const DictationNotice({super.key, required this.controller});

  final DictationController controller;

  @override
  Widget build(BuildContext context) {
    final c = controller;
    final input = c._inputId.isEmpty ? 'the default microphone' : 'microphone ${c._inputId}';
    final message = switch (c.phase) {
      DictationPhase.idle => c.error ?? '',
      DictationPhase.preparing => 'Checking microphone settings…',
      DictationPhase.consent => c._provider == 'whisper-local'
          ? 'Record up to ${DictationController._seconds} seconds from $input for local Whisper transcription?'
          : 'Send up to ${DictationController._seconds} seconds from $input to ${c._account!.selector} for transcription?',
      DictationPhase.opening => 'Waiting for microphone audio…',
      DictationPhase.recording => 'Listening… tap the mic to finish.',
      DictationPhase.transcribing => 'Transcribing…',
    };
    if (c.error != null) {
      return Text(message, style: TextStyle(color: Theme.of(context).colorScheme.error));
    }
    return Row(
      key: ValueKey(c._generation),
      children: [
        Expanded(child: Text(message)),
        if (c.phase == DictationPhase.consent)
          TextButton(onPressed: c.allow, child: const Text('Allow once')),
        TextButton(onPressed: c.cancel, child: const Text('Discard')),
      ],
    );
  }
}
