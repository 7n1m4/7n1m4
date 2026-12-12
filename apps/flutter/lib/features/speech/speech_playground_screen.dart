// SPDX-License-Identifier: GPL-3.0-or-later

// Speech playground: the feature caller for the daemon's `speech.synthesize`
// and `stt.transcribe` verbs. Text + voice go in, returned audio plays back;
// a picked WAV file goes in, the transcript comes back. The live-relay
// section below also captures the microphone (record plugin, slice B) while
// connected; permission denial surfaces honestly instead of a fake mic.

import 'dart:convert';
import 'dart:typed_data';
import 'dart:async';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/material.dart';

import '../../daemon_client/daemon_client.dart';
import '../../daemon_client/live_session_client.dart';
import '../../speech/pcm_player.dart';
import '../../speech/record_mic_input.dart';
import '../../speech/wav_pcm_source.dart';
import 'live_session_controller.dart';

/// One picked audio file. Decouples the native picker from tests, which can
/// supply bytes directly (same shape as `CardFileSelection` in cards).
class SpeechAudioPick {
  const SpeechAudioPick({required this.name, required this.bytes});

  final String name;
  final Uint8List bytes;
}

/// The daemon + device calls behind the playground, injectable so widget
/// tests never touch the network, a file dialog, or an audio device.
class SpeechPlaygroundPorts {
  SpeechPlaygroundPorts({
    required this.synthesize,
    required this.transcribe,
    required this.pickWav,
    required this.play,
    this.disposePlayer,
  });

  /// Production ports over [client]: synthesize/transcribe hit the daemon,
  /// picking opens the platform dialog, playback runs through [PcmPlayer].
  factory SpeechPlaygroundPorts.production(DaemonClient client) {
    final player = PcmPlayer();
    return SpeechPlaygroundPorts(
      synthesize: ({required providerId, required text, voice}) =>
          client.speechSynthesize(
            providerId: providerId,
            text: text,
            voice: voice,
            responseFormat: 'wav',
          ),
      transcribe: (bytes) => client.sttTranscribe(audio: base64Encode(bytes)),
      pickWav: _pickWavFile,
      play: (bytes, {required sampleRate}) =>
          player.play(bytes, sampleRate: sampleRate),
      disposePlayer: player.dispose,
    );
  }

  final Future<Map<String, dynamic>> Function({
    required String providerId,
    required String text,
    String? voice,
  })
  synthesize;
  final Future<String> Function(Uint8List bytes) transcribe;
  final Future<SpeechAudioPick?> Function() pickWav;

  /// Play PCM16 bytes at [sampleRate].
  final Future<void> Function(Uint8List bytes, {required int sampleRate}) play;
  final Future<void> Function()? disposePlayer;
}

/// Injectable live-relay surface so widget tests never touch the network
/// or an audio device. Production wraps [LiveSessionRelayClient] in a
/// [LiveSessionController] with the record-plugin mic wired (slice B).
class LiveRelayPorts {
  LiveRelayPorts({
    required this.start,
    required this.stop,
    required this.sendText,
    required this.stateStream,
    required this.transcripts,
    required this.unavailableReason,
    this.micActive,
    this.micUnavailableReason,
    this.dispose,
  });

  final Future<LiveSessionState> Function() start;
  final Future<void> Function() stop;
  final Future<bool> Function(String text) sendText;
  final Stream<LiveSessionState> stateStream;
  final Stream<LiveTranscriptLine> transcripts;
  final String? Function() unavailableReason;

  /// Whether mic capture is running. Null in tests that do not model a mic.
  final bool Function()? micActive;

  /// Why the mic is unavailable (e.g. permission denied), or null when it is
  /// capturing / not attempted.
  final String? Function()? micUnavailableReason;
  final Future<void> Function()? dispose;
}

Future<SpeechAudioPick?> _pickWavFile() async {
  final file = await FilePicker.pickFile(
    dialogTitle: 'Pick a WAV file to transcribe',
    type: FileType.custom,
    allowedExtensions: const <String>['wav'],
  );
  if (file == null) return null;
  return SpeechAudioPick(name: file.name, bytes: await file.readAsBytes());
}

/// Minimal speech test bench. Synthesized audio is requested as WAV so it can
/// play back immediately: a RIFF/WAVE reply is decoded to PCM16, anything
/// else is treated as raw PCM16 at 24 kHz (the `PcmPlayer` default).
class SpeechPlaygroundScreen extends StatefulWidget {
  const SpeechPlaygroundScreen({
    super.key,
    required this.client,
    this.ports,
    this.liveRelay,
  });

  /// Injected in tests; production builds [SpeechPlaygroundPorts.production].
  final SpeechPlaygroundPorts? ports;

  /// Injected live-relay ports in tests; production builds a controller.
  final LiveRelayPorts? liveRelay;
  final DaemonClient client;

  @override
  State<SpeechPlaygroundScreen> createState() => _SpeechPlaygroundScreenState();
}

class _SpeechPlaygroundScreenState extends State<SpeechPlaygroundScreen> {
  final TextEditingController _textController = TextEditingController(
    text: 'Hello from the speech playground.',
  );
  final TextEditingController _providerController = TextEditingController(
    text: 'openai-compatible-audio-speech',
  );
  final TextEditingController _voiceController = TextEditingController();
  final TextEditingController _liveTextController = TextEditingController();

  SpeechPlaygroundPorts? _ownPorts;
  bool _synthBusy = false;
  bool _transcribeBusy = false;
  String? _status;
  String? _error;
  String? _transcript;
  String? _pickedName;

  LiveSessionController? _liveController;
  StreamSubscription<LiveSessionState>? _liveStateSub;
  StreamSubscription<LiveTranscriptLine>? _liveTranscriptSub;
  LiveSessionState _liveState = LiveSessionState.idle;
  String? _liveReason;
  bool _liveMicActive = false;
  String? _liveMicReason;
  final List<LiveTranscriptLine> _liveLines = <LiveTranscriptLine>[];

  SpeechPlaygroundPorts get _ports =>
      widget.ports ??
      (_ownPorts ??= SpeechPlaygroundPorts.production(widget.client));

  LiveRelayPorts get _livePorts {
    final injected = widget.liveRelay;
    if (injected != null) return injected;
    final controller = _liveController ??= LiveSessionController(
      client: LiveSessionRelayClient(client: widget.client),
      mic: RecordMicInput(),
    );
    return LiveRelayPorts(
      start: controller.start,
      stop: controller.stop,
      sendText: controller.sendText,
      stateStream: controller.stateStream,
      transcripts: controller.transcripts,
      unavailableReason: () => controller.unavailableReason,
      micActive: () => controller.micActive,
      micUnavailableReason: () => controller.micUnavailableReason,
      dispose: controller.dispose,
    );
  }

  @override
  void initState() {
    super.initState();
    _liveStateSub = _livePorts.stateStream.listen((state) {
      if (!mounted) return;
      setState(() {
        _liveState = state;
        _liveReason = _livePorts.unavailableReason();
        _liveMicActive = _livePorts.micActive?.call() ?? false;
        _liveMicReason = _livePorts.micUnavailableReason?.call();
      });
    });
    _liveTranscriptSub = _livePorts.transcripts.listen((line) {
      if (!mounted) return;
      setState(() => _liveLines.add(line));
    });
  }

  @override
  void dispose() {
    _textController.dispose();
    _providerController.dispose();
    _voiceController.dispose();
    _liveTextController.dispose();
    _liveStateSub?.cancel();
    _liveTranscriptSub?.cancel();
    _livePorts.dispose?.call();
    _ownPorts?.disposePlayer?.call();
    super.dispose();
  }

  bool get _liveActive =>
      _liveState == LiveSessionState.connecting ||
      _liveState == LiveSessionState.connected;

  Future<void> _toggleLive() async {
    if (_liveActive) {
      await _livePorts.stop();
    } else {
      setState(() => _liveLines.clear());
      await _livePorts.start();
    }
    if (!mounted) return;
    setState(() {
      _liveReason = _livePorts.unavailableReason();
      _liveMicActive = _livePorts.micActive?.call() ?? false;
      _liveMicReason = _livePorts.micUnavailableReason?.call();
    });
  }

  Future<void> _sendLiveText() async {
    final text = _liveTextController.text.trim();
    if (text.isEmpty) return;
    await _livePorts.sendText(text);
    if (!mounted) return;
    setState(() => _liveTextController.clear());
  }

  String _failureText(Object error) =>
      error is DaemonClientException ? error.message : error.toString();

  Future<void> _synthesizeAndPlay() async {
    final text = _textController.text.trim();
    final providerId = _providerController.text.trim();
    if (text.isEmpty || providerId.isEmpty) {
      setState(() => _error = 'Enter test text and a provider id first.');
      return;
    }
    setState(() {
      _synthBusy = true;
      _error = null;
      _status = null;
    });
    try {
      final voice = _voiceController.text.trim();
      final reply = await _ports.synthesize(
        providerId: providerId,
        text: text,
        voice: voice.isEmpty ? null : voice,
      );
      final encoded = reply['audio'];
      if (encoded is! String || encoded.isEmpty) {
        throw const FormatException(
          'Daemon replied without audio. Check the provider is admitted '
          'for speech.synthesize in the providers screen.',
        );
      }
      final bytes = base64Decode(encoded);
      if (bytes.isEmpty) {
        throw const FormatException('Daemon returned empty audio.');
      }
      final (pcm, sampleRate) = await _pcmForPlayback(bytes);
      await _ports.play(pcm, sampleRate: sampleRate);
      if (!mounted) return;
      setState(() => _status = 'Played ${bytes.length} bytes of audio.');
    } on Object catch (error) {
      if (!mounted) return;
      setState(() => _error = _failureText(error));
    } finally {
      if (mounted) setState(() => _synthBusy = false);
    }
  }

  /// WAV replies decode through [WavPcmSource] and repack to PCM16 (mono
  /// first channel via the interleaved decode); other bytes are raw PCM16.
  Future<(Uint8List, int)> _pcmForPlayback(Uint8List bytes) async {
    final isWav =
        bytes.length >= 12 &&
        String.fromCharCodes(bytes.sublist(0, 4)) == 'RIFF' &&
        String.fromCharCodes(bytes.sublist(8, 12)) == 'WAVE';
    if (!isWav) return (bytes, 24000);
    final source = WavPcmSource.fromBytes(bytes);
    final samples = await source.open().toList();
    final out = Uint8List(samples.length * 2);
    final view = ByteData.sublistView(out);
    for (var i = 0; i < samples.length; i++) {
      final clamped = samples[i].clamp(-1.0, 1.0);
      view.setInt16(i * 2, (clamped * 32767.0).round(), Endian.little);
    }
    return (out, source.sampleRate);
  }

  Future<void> _pickAndTranscribe() async {
    setState(() {
      _transcribeBusy = true;
      _error = null;
    });
    try {
      final pick = await _ports.pickWav();
      if (!mounted) return;
      if (pick == null) {
        setState(() => _transcribeBusy = false);
        return;
      }
      setState(() => _pickedName = pick.name);
      final text = await _ports.transcribe(pick.bytes);
      if (!mounted) return;
      setState(() => _transcript = text);
    } on Object catch (error) {
      if (!mounted) return;
      setState(() => _error = _failureText(error));
    } finally {
      if (mounted) setState(() => _transcribeBusy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final error = _error;
    return ListView(
      padding: const EdgeInsets.all(16),
      children: <Widget>[
        TextField(
          controller: _textController,
          decoration: const InputDecoration(labelText: 'Test text'),
          maxLines: 3,
        ),
        const SizedBox(height: 12),
        TextField(
          controller: _providerController,
          decoration: const InputDecoration(labelText: 'Provider id'),
        ),
        const SizedBox(height: 12),
        TextField(
          controller: _voiceController,
          decoration: const InputDecoration(
            labelText: 'Voice (optional)',
            hintText: 'Provider default when empty',
          ),
        ),
        const SizedBox(height: 16),
        FilledButton.icon(
          onPressed: _synthBusy ? null : _synthesizeAndPlay,
          icon: _synthBusy
              ? const SizedBox(
                  width: 18,
                  height: 18,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : const Icon(Icons.play_arrow),
          label: const Text('Synthesize and play'),
        ),
        if (_status != null) ...<Widget>[
          const SizedBox(height: 12),
          Text(_status!),
        ],
        const Divider(height: 32),
        Text(
          _pickedName == null
              ? 'No WAV file picked yet.'
              : 'Picked: $_pickedName',
        ),
        const SizedBox(height: 12),
        FilledButton.icon(
          onPressed: _transcribeBusy ? null : _pickAndTranscribe,
          icon: _transcribeBusy
              ? const SizedBox(
                  width: 18,
                  height: 18,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : const Icon(Icons.upload_file),
          label: const Text('Pick WAV and transcribe'),
        ),
        if (_transcript != null) ...<Widget>[
          const SizedBox(height: 12),
          TextField(
            key: const Key('speech-transcript'),
            controller: TextEditingController(text: _transcript),
            readOnly: true,
            decoration: const InputDecoration(labelText: 'Transcript'),
            maxLines: null,
          ),
        ],
        if (error != null) ...<Widget>[
          const SizedBox(height: 16),
          Text(
            error,
            style: TextStyle(color: Theme.of(context).colorScheme.error),
          ),
        ],
        const SizedBox(height: 24),
        const Text(
          'Live relay (voice + text)',
          style: TextStyle(fontSize: 16, fontWeight: FontWeight.w600),
        ),
        Text('State: ${_liveState.name}'),
        if (_liveReason != null) Text('Unavailable: $_liveReason'),
        Row(
          children: <Widget>[
            Icon(
              _liveMicActive ? Icons.mic : Icons.mic_off,
              key: const Key('live-relay-mic-icon'),
            ),
            const SizedBox(width: 8),
            Expanded(
              child: Text(
                _liveMicActive
                    ? 'Microphone capturing'
                    : _liveMicReason != null
                    ? 'Microphone unavailable: $_liveMicReason'
                    : 'Microphone idle',
                key: const Key('live-relay-mic-state'),
              ),
            ),
          ],
        ),
        const SizedBox(height: 8),
        FilledButton.icon(
          onPressed: _toggleLive,
          icon: Icon(_liveActive ? Icons.stop : Icons.play_arrow),
          label: Text(_liveActive ? 'Stop live relay' : 'Start live relay'),
        ),
        const SizedBox(height: 12),
        TextField(
          key: const Key('live-relay-text'),
          controller: _liveTextController,
          enabled: _liveState == LiveSessionState.connected,
          decoration: const InputDecoration(labelText: 'Live text'),
        ),
        const SizedBox(height: 8),
        FilledButton.icon(
          onPressed: _liveState == LiveSessionState.connected
              ? _sendLiveText
              : null,
          icon: const Icon(Icons.send),
          label: const Text('Send'),
        ),
        if (_liveLines.isNotEmpty) ...<Widget>[
          const SizedBox(height: 12),
          for (final line in _liveLines) Text('${line.role}: ${line.text}'),
        ],
      ],
    );
  }
}
