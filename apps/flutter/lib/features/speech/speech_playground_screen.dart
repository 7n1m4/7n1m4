// SPDX-License-Identifier: MIT

// Speech playground: the feature caller for the daemon's `speech.synthesize`
// and `stt.transcribe` verbs. Text + voice go in, returned audio plays back;
// a picked WAV or one consented recording returns a single transcript.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:material_ui/material_ui.dart';

import '../../daemon_client/daemon_client.dart';
import '../../speech/mic_input.dart';
import '../../speech/pcm_player.dart';
import '../../speech/wav_pcm_source.dart';
import '../providers/provider_policy.dart';
import 'dictation_controller.dart';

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

Future<SpeechAudioPick?> _pickWavFile() async {
  final file = await FilePicker.pickFile(
    dialogTitle: 'Pick a WAV file to transcribe',
    type: FileType.custom,
    allowedExtensions: const <String>['wav'],
  );
  if (file == null) return null;
  final bytes = BytesBuilder(copy: false);
  await for (final chunk in file.readAsByteStream()) {
    if (chunk.length + bytes.length >= maxTranscriptionClipBytes) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'WAV too large for transcription. Choose a shorter clip.',
      );
    }
    bytes.add(chunk);
  }
  return SpeechAudioPick(name: file.name, bytes: bytes.takeBytes());
}

/// Minimal speech test bench. Synthesized audio is requested as WAV so it can
/// play back immediately: a RIFF/WAVE reply is decoded to PCM16, anything
/// else is treated as raw PCM16 at 24 kHz (the `PcmPlayer` default).
class SpeechPlaygroundScreen extends StatefulWidget {
  const SpeechPlaygroundScreen({
    super.key,
    required this.client,
    this.ports,
    this.micInput,
  });

  /// Injected in tests; production builds [SpeechPlaygroundPorts.production].
  final SpeechPlaygroundPorts? ports;

  /// Capture override for tests; production opens the mic only after consent.
  final MicInput? micInput;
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
  final TextEditingController _transcript = TextEditingController();

  SpeechPlaygroundPorts? _ownPorts;
  bool _synthBusy = false;
  bool _transcribeBusy = false;
  String? _status;
  String? _error;
  String? _pickedName;
  DictationController? _dictation;

  SpeechPlaygroundPorts get _ports =>
      widget.ports ??
      (_ownPorts ??= SpeechPlaygroundPorts.production(widget.client));

  @override
  void didUpdateWidget(SpeechPlaygroundScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.client != widget.client || oldWidget.micInput != widget.micInput) {
      unawaited(_dictation?.dispose());
      _dictation = null;
    }
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!Visibility.of(context) || !TickerMode.valuesOf(context).enabled) {
      _dictation?.cancel();
    }
  }

  @override
  void dispose() {
    _textController.dispose();
    _providerController.dispose();
    _voiceController.dispose();
    _transcript.dispose();
    unawaited(_dictation?.dispose());
    _ownPorts?.disposePlayer?.call();
    super.dispose();
  }

  void _toggleMic() {
    final mic = _dictation ??= DictationController(
      client: widget.client,
      mic: widget.micInput,
      onChanged: () => setState(() {}),
    );
    if (mic.recording) {
      unawaited(mic.finish());
    } else if (!mic.active) {
      _error = null;
      _pickedName = null;
      _transcript.clear();
      unawaited(mic.request((text) => setState(() => _transcript.text = text)));
    }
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
    if (isRetiredProvider(providerId)) {
      setState(() => _error = 'Choose a supported speech provider.');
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
      final (pcm, sampleRate) = WavPcmSource.forPlayback(bytes);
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
      setState(() => _transcript.text = text);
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
    final mic = _dictation;
    final recording = mic?.recording ?? false;
    final active = mic?.active ?? false;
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
          onPressed: _transcribeBusy || active ? null : _pickAndTranscribe,
          icon: _transcribeBusy
              ? const SizedBox(
                  width: 18,
                  height: 18,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : const Icon(Icons.upload_file),
          label: const Text('Pick WAV and transcribe'),
        ),
        const SizedBox(height: 12),
        FilledButton.icon(
          key: const Key('speech-mic-button'),
          onPressed: _transcribeBusy || (active && !recording) ? null : _toggleMic,
          icon: Icon(recording ? Icons.stop : Icons.mic),
          label: Text(recording ? 'Finish dictation' : 'Dictate with microphone'),
        ),
        if (mic != null && (active || mic.error != null))
          DictationNotice(controller: mic),
        if (_transcript.text.isNotEmpty) ...<Widget>[
          const SizedBox(height: 12),
          TextField(
            key: const Key('speech-transcript'),
            controller: _transcript,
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
      ],
    );
  }
}
