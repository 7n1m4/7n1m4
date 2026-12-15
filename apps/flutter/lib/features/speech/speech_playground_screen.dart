// SPDX-License-Identifier: MIT

// Speech playground: the feature caller for the daemon's `speech.synthesize`
// and `stt.transcribe` verbs. Text + voice go in, returned audio plays back;
// a picked WAV file goes in, the transcript comes back. The live-relay
// section below also captures the microphone (record plugin, slice B) while
// connected; permission denial surfaces honestly instead of a fake mic.

import 'dart:convert';
import 'dart:typed_data';
import 'dart:async';

import 'package:file_picker/file_picker.dart';
import 'package:material_ui/material_ui.dart';

import '../../daemon_client/daemon_client.dart';
import '../../daemon_client/live_session_client.dart';
import '../../daemon_client/stt_session_client.dart';
import '../../speech/mic_input.dart';
import '../../speech/pcm_player.dart';
import '../../speech/record_mic_input.dart';
import '../../speech/wav_pcm_source.dart';
import 'live_session_controller.dart';
import 'stt_session_controller.dart';
import 'vad_gate.dart';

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

/// Injectable live-transcribe (streaming STT) surface so widget tests never
/// touch the network or an audio device. Production wraps
/// [SttSessionClient] in a [SttSessionController] with the record-plugin
/// mic wired (16 kHz PCM16).
class SttSessionPorts {
  SttSessionPorts({
    required this.start,
    required this.stop,
    required this.stateStream,
    required this.transcripts,
    required this.unavailableReason,
    required this.micActive,
    required this.micUnavailableReason,
    this.interimText,
    this.dispose,
  });

  final Future<SttSessionState> Function() start;
  final Future<void> Function() stop;
  final Stream<SttSessionState> stateStream;
  final Stream<SttTranscriptLine> transcripts;
  final String? Function() unavailableReason;
  final bool Function() micActive;
  final String? Function() micUnavailableReason;
  final String? Function()? interimText;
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
    this.sttSession,
    this.micInput,
  });

  /// Injected in tests; production builds [SpeechPlaygroundPorts.production].
  final SpeechPlaygroundPorts? ports;

  /// Injected live-relay ports in tests; production builds a controller.
  final LiveRelayPorts? liveRelay;

  /// Injected live-transcribe ports in tests; production builds a controller.
  final SttSessionPorts? sttSession;

  /// Capture override for tests/headless builds, mirroring chat's
  /// `micInput` seam. Production defaults to [RecordMicInput] for the
  /// live-transcribe controller.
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

  SttSessionController? _sttController;
  StreamSubscription<SttSessionState>? _sttStateSub;
  StreamSubscription<SttTranscriptLine>? _sttTranscriptSub;
  SttSessionState _sttState = SttSessionState.idle;
  String? _sttReason;
  bool _sttMicActive = false;
  String? _sttMicReason;
  String _sttInterim = '';
  final List<String> _sttFinalLines = <String>[];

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

  SttSessionPorts get _sttPorts {
    final injected = widget.sttSession;
    if (injected != null) return injected;
    final controller = _sttController ??= SttSessionController(
      client: SttSessionClient(client: widget.client),
      mic: widget.micInput ?? RecordMicInput(),
    );
    return SttSessionPorts(
      start: controller.start,
      stop: controller.stop,
      stateStream: controller.stateStream,
      transcripts: controller.transcripts,
      unavailableReason: () => controller.unavailableReason,
      micActive: () => controller.micActive,
      micUnavailableReason: () => controller.micUnavailableReason,
      interimText: () => controller.interimText,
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
    _sttStateSub = _sttPorts.stateStream.listen((state) {
      if (!mounted) return;
      setState(() {
        _sttState = state;
        _sttReason = _sttPorts.unavailableReason();
        _sttMicActive = _sttPorts.micActive();
        _sttMicReason = _sttPorts.micUnavailableReason();
      });
    });
    _sttTranscriptSub = _sttPorts.transcripts.listen((line) {
      if (!mounted) return;
      setState(() {
        switch (line.kind) {
          case SttTranscriptKind.interim:
            _sttInterim = line.text;
          case SttTranscriptKind.finalLine:
            _sttInterim = '';
            _sttFinalLines.add(line.text);
          case SttTranscriptKind.error:
            _sttReason = line.text;
        }
      });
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
    _sttStateSub?.cancel();
    _sttTranscriptSub?.cancel();
    _sttPorts.dispose?.call();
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

  bool get _sttActive =>
      _sttState == SttSessionState.connecting ||
      _sttState == SttSessionState.connected;

  /// Apply the persisted hearing VAD settings (`settings/hearing`:
  /// `vadThreshold` + `detectionMode`) to the owned controller before a
  /// live-transcribe start, mirroring chat dictation. Fail-soft: any read
  /// error leaves the gate disabled (pass-through), never blocks the
  /// session. Injected [SttSessionPorts] own no controller, so this is a
  /// no-op for them.
  Future<void> _applyVadSettings() async {
    final controller = _sttController;
    if (controller == null) return;
    try {
      final hearing = await widget.client.settingsGet('hearing');
      controller.setVadGate(VadGate.fromSettings(hearing));
    } on Object {
      controller.setVadGate(VadGate.disabled());
    }
  }

  Future<void> _toggleStt() async {
    if (_sttActive) {
      await _sttPorts.stop();
    } else {
      setState(() {
        _sttFinalLines.clear();
        _sttInterim = '';
      });
      await _applyVadSettings();
      await _sttPorts.start();
    }
    if (!mounted) return;
    setState(() {
      _sttReason = _sttPorts.unavailableReason();
      _sttMicActive = _sttPorts.micActive();
      _sttMicReason = _sttPorts.micUnavailableReason();
      _sttInterim = _sttPorts.interimText?.call() ?? _sttInterim;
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
        const SizedBox(height: 24),
        const Text(
          'Live transcribe',
          style: TextStyle(fontSize: 16, fontWeight: FontWeight.w600),
        ),
        Text('Transcribe state: ${_sttState.name}'),
        if (_sttReason != null) Text('Unavailable: $_sttReason'),
        Row(
          children: <Widget>[
            Icon(
              _sttMicActive ? Icons.record_voice_over : Icons.mic_none,
              key: const Key('live-transcribe-mic-icon'),
            ),
            const SizedBox(width: 8),
            Expanded(
              child: Text(
                _sttMicActive
                    ? 'Transcribe mic capturing'
                    : _sttMicReason != null
                    ? 'Transcribe mic unavailable: $_sttMicReason'
                    : 'Transcribe mic idle',
                key: const Key('live-transcribe-mic-state'),
              ),
            ),
          ],
        ),
        const SizedBox(height: 8),
        FilledButton.icon(
          onPressed: _toggleStt,
          icon: Icon(_sttActive ? Icons.stop : Icons.play_arrow),
          label: Text(
            _sttActive ? 'Stop live transcribe' : 'Start live transcribe',
          ),
        ),
        if (_sttInterim.isNotEmpty) ...<Widget>[
          const SizedBox(height: 12),
          Text(
            _sttInterim,
            key: const Key('live-transcribe-interim'),
            style: const TextStyle(fontStyle: FontStyle.italic),
          ),
        ],
        if (_sttFinalLines.isNotEmpty) ...<Widget>[
          const SizedBox(height: 12),
          for (final line in _sttFinalLines) Text(line),
        ],
      ],
    );
  }
}
