// SPDX-License-Identifier: MIT
//
// W264 TDD sweep for SpeechPlaygroundScreen: synthesized-playback and
// file-transcribe flows (injected ports), failure/unmount branches, and the
// production ports factory (stubbed DaemonClient verbs + fake file picker).
// One-shot microphone capture uses local PCM and explicit per-take consent.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:cross_file/cross_file.dart';
import 'package:file_picker/file_picker.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:plugin_platform_interface/plugin_platform_interface.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/speech/speech_playground_screen.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/record_mic_input.dart';

import '../support/fakes.dart';

final Uint8List _rawPcm = Uint8List.fromList(<int>[1, 0, 2, 0]);

Uint8List _wavBytes(List<int> samples, int sampleRate) {
  final data = Uint8List(samples.length * 2);
  final dv = ByteData.sublistView(data);
  for (var i = 0; i < samples.length; i++) {
    dv.setInt16(i * 2, samples[i], Endian.little);
  }
  final out = Uint8List(44 + data.length);
  final v = ByteData.sublistView(out);
  out.setAll(0, 'RIFF'.codeUnits);
  v.setUint32(4, 36 + data.length, Endian.little);
  out.setAll(8, 'WAVE'.codeUnits);
  out.setAll(12, 'fmt '.codeUnits);
  v.setUint32(16, 16, Endian.little);
  v.setUint16(20, 1, Endian.little);
  v.setUint16(22, 1, Endian.little);
  v.setUint32(24, sampleRate, Endian.little);
  v.setUint32(28, sampleRate * 2, Endian.little);
  v.setUint16(32, 2, Endian.little);
  v.setUint16(34, 16, Endian.little);
  out.setAll(36, 'data'.codeUnits);
  v.setUint32(40, data.length, Endian.little);
  out.setRange(44, out.length, data);
  return out;
}

class _PortsFake {
  Map<String, dynamic> synthReply = <String, dynamic>{
    'audio': base64Encode(_rawPcm),
  };
  Object? synthError;
  Completer<Map<String, dynamic>>? synthGate;
  final List<String> synthProviders = <String>[];
  final List<String> synthTexts = <String>[];
  final List<String?> synthVoices = <String?>[];

  SpeechAudioPick? pickResult;
  Object? pickError;
  Completer<SpeechAudioPick?>? pickGate;
  String transcribeResult = 'hello transcript';
  Object? transcribeError;
  final List<Uint8List> transcribedBytes = <Uint8List>[];

  Object? playError;
  final List<Uint8List> playedPcm = <Uint8List>[];
  final List<int> playedRates = <int>[];
  int disposePlayerCalls = 0;

  SpeechPlaygroundPorts build() => SpeechPlaygroundPorts(
    synthesize: ({required providerId, required text, voice}) async {
      synthProviders.add(providerId);
      synthTexts.add(text);
      synthVoices.add(voice);
      final gate = synthGate;
      if (gate != null) return gate.future;
      final err = synthError;
      if (err != null) throw err;
      return synthReply;
    },
    transcribe: (bytes) async {
      transcribedBytes.add(bytes);
      final err = transcribeError;
      if (err != null) throw err;
      return transcribeResult;
    },
    pickWav: () async {
      final gate = pickGate;
      if (gate != null) return gate.future;
      final err = pickError;
      if (err != null) throw err;
      return pickResult;
    },
    play: (bytes, {required sampleRate}) async {
      playedPcm.add(bytes);
      playedRates.add(sampleRate);
      final err = playError;
      if (err != null) throw err;
    },
    disposePlayer: () async {
      disposePlayerCalls++;
    },
  );
}

class _PlaygroundMic implements MicInput, MicReasonProbe {
  @override
  String? micUnavailableReason;
  late StreamController<MicChunk> chunks;
  int starts = 0;
  int stops = 0;

  @override
  Stream<MicChunk> start() {
    starts++;
    // Cancellation, including the permission-denial path, must settle on
    // this widget's fake clock before another take can begin.
    chunks = StreamController<MicChunk>(
      sync: true,
      onCancel: () => Future<void>.value(),
    );
    if (micUnavailableReason != null) unawaited(chunks.close());
    return chunks.stream;
  }

  @override
  Future<void> stop() async {
    stops++;
  }
}

class _ProdClient extends FakeChatClient {
  Map<String, dynamic> lastSynthArgs = <String, dynamic>{};
  Object? synthError;
  Uint8List? lastTranscribeAudio;
  String? lastTranscribeProvider;
  int transcribeCalls = 0;

  @override
  Future<Map<String, dynamic>> speechSynthesize({
    required String providerId,
    required String text,
    String? voice,
    String? model,
    String? apiKey,
    String? baseUrl,
    double? speed,
    double? pitch,
    String? responseFormat,
    Map<String, dynamic>? extra,
  }) async {
    lastSynthArgs = <String, dynamic>{
      'providerId': providerId,
      'text': text,
      'voice': voice,
      'responseFormat': responseFormat,
    };
    final err = synthError;
    if (err != null) throw err;
    return <String, dynamic>{'audio': base64Encode(_rawPcm)};
  }

  @override
  Future<String> sttTranscribe({
    String? path,
    String? audio,
    String? data,
    int? sampleRate,
    String? language,
    String? providerId,
    String? expectedProviderId,
    int? expectedUpdatedAt,
    String? model,
  }) async {
    transcribeCalls++;
    lastTranscribeProvider = providerId;
    lastTranscribeAudio = audio == null ? null : base64Decode(audio);
    return 'prod transcript';
  }
}

final class _PickedFile extends PlatformFile {
  _PickedFile(this.name, this.bytes) : uri = Uri.file('/picked/$name');

  @override
  final String name;

  @override
  final Uri uri;

  final Uint8List bytes;

  @override
  XFile get xFile => XFile.fromData(bytes, name: name);

  @override
  int? lengthSync() => bytes.length;

  @override
  Future<int?> length() async => bytes.length;

  @override
  Future<Uint8List> readAsBytes() async => bytes;

  bool released = false;

  @override
  Stream<Uint8List> readAsByteStream() {
    // An oversized first chunk exits await-for early. Its cancellation
    // must complete on this widget's clock before another pick is allowed.
    final stream = StreamController<Uint8List>(onCancel: () async {
      released = true;
    });
    stream.add(bytes);
    unawaited(stream.close());
    return stream.stream;
  }
}

final class _FakePicker extends FilePickerPlatform
    with MockPlatformInterfaceMixin {
  _PickedFile? file;
  String? dialogTitle;
  FileType? type;
  List<String>? allowedExtensions;

  @override
  Future<PlatformFile?> pickFile({
    String? dialogTitle,
    String? initialDirectory,
    FileType type = FileType.any,
    List<String>? allowedExtensions,
    Function(FilePickerStatus)? onFileLoading,
    int compressionQuality = 0,
    AndroidOptions androidOptions = const AndroidOptions(),
    DarwinOptions darwinOptions = const DarwinOptions(),
    WindowsOptions windowsOptions = const WindowsOptions(),
    LinuxOptions linuxOptions = const LinuxOptions(),
    WebOptions webOptions = const WebOptions(),
  }) async {
    this.dialogTitle = dialogTitle;
    this.type = type;
    this.allowedExtensions = allowedExtensions;
    return file;
  }
}

Widget _host({
  required DaemonClient client,
  SpeechPlaygroundPorts? ports,
  MicInput? mic,
}) => MaterialApp(
  home: Scaffold(
    body: SpeechPlaygroundScreen(
      client: client,
      ports: ports,
      micInput: mic,
    ),
  ),
);

Future<void> _pumpScreen(WidgetTester tester, Widget widget) async {
  await tester.binding.setSurfaceSize(const Size(1000, 4000));
  addTearDown(() => tester.binding.setSurfaceSize(null));
  await tester.pumpWidget(widget);
  await tester.pump();
}

Finder _buttonWith(String label) => find.ancestor(
  of: find.text(label),
  matching: find.bySubtype<FilledButton>(),
);

void main() {
  group('SpeechAudioPick + production ports factory', () {
    test('SpeechAudioPick stores name and bytes verbatim', () {
      final pick = SpeechAudioPick(name: 'a.wav', bytes: _rawPcm);
      expect(pick.name, 'a.wav');
      expect(pick.bytes, _rawPcm);
    });

    test('production synthesize/transcribe closures hit the client', () async {
      final client = _ProdClient();
      addTearDown(client.dispose);
      final ports = SpeechPlaygroundPorts.production(client);

      final reply = await ports.synthesize(
        providerId: 'openai-compatible-audio-speech:voice',
        text: 'say this',
        voice: 'alice',
      );
      expect(reply['audio'], base64Encode(_rawPcm));
      expect(client.lastSynthArgs, <String, dynamic>{
        'providerId': 'openai-compatible-audio-speech:voice',
        'text': 'say this',
        'voice': 'alice',
        'responseFormat': 'wav',
      });

      final text = await ports.transcribe(Uint8List.fromList(<int>[1, 2, 3]));
      expect(text, 'prod transcript');
      expect(client.lastTranscribeAudio, Uint8List.fromList(<int>[1, 2, 3]));

      // Empty PCM is rejected by PcmPlayer synchronously; the closure must
      // forward. disposePlayer is wired and runs without a device.
      expect(
        () => ports.play(Uint8List(0), sampleRate: 24000),
        throwsArgumentError,
      );
      expect(ports.disposePlayer, isNotNull);
      await ports.disposePlayer!.call();
    });

    testWidgets('production ports surface synth error message in screen', (
      tester,
    ) async {
      final client = _ProdClient()
        ..synthError = const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'provider not admitted',
        );
      addTearDown(client.dispose);
      await _pumpScreen(
        tester,
        _host(client: client),
      );

      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pump();

      expect(find.text('provider not admitted'), findsOneWidget);
      expect(client.lastSynthArgs['providerId'],
          'openai-compatible-audio-speech');
      expect(client.lastSynthArgs['responseFormat'], 'wav');
    });

    testWidgets('production pickWav reads picked file then transcribes', (
      tester,
    ) async {
      final client = _ProdClient();
      addTearDown(client.dispose);
      final original = FilePickerPlatform.instance;
      final picker = _FakePicker()
        ..file = _PickedFile('clip.wav', Uint8List.fromList(<int>[9, 8, 7]));
      FilePickerPlatform.instance = picker;
      addTearDown(() => FilePickerPlatform.instance = original);

      await _pumpScreen(
        tester,
        _host(client: client),
      );
      await tester.tap(find.text('Pick WAV and transcribe'));
      await tester.pump();
      await tester.pump();
      await tester.pump();

      expect(find.text('Picked: clip.wav'), findsOneWidget);
      expect(
        tester
            .widget<TextField>(find.byKey(const Key('speech-transcript')))
            .controller!
            .text,
        'prod transcript',
      );
      expect(client.transcribeCalls, 1);
      expect(client.lastTranscribeAudio, Uint8List.fromList(<int>[9, 8, 7]));
      expect(picker.dialogTitle, 'Pick a WAV file to transcribe');
      expect(picker.type, FileType.custom);
      expect(picker.allowedExtensions, <String>['wav']);
    });

    testWidgets('oversized WAV remains local and a subsequent pick can transcribe', (tester) async {
      final client = _ProdClient();
      addTearDown(client.dispose);
      final original = FilePickerPlatform.instance;
      final oversized = _PickedFile('too-long.wav', Uint8List(786432));
      final picker = _FakePicker()..file = oversized;
      FilePickerPlatform.instance = picker;
      addTearDown(() => FilePickerPlatform.instance = original);
      await _pumpScreen(tester, _host(client: client));
      await tester.tap(find.text('Pick WAV and transcribe'));
      await tester.pump();
      await tester.pump();
      expect(client.transcribeCalls, 0);
      expect(oversized.released, isTrue);
      expect(find.textContaining('WAV too large'), findsOneWidget);
      final brief = _PickedFile('brief.wav', _wavBytes([1, 2, 3], 16000));
      picker.file = brief;
      await tester.tap(find.text('Pick WAV and transcribe'));
      await tester.pump();
      await tester.pump();
      expect(client.transcribeCalls, 1);
      expect(brief.released, isTrue);
      expect(client.lastTranscribeAudio, brief.bytes);
      expect(find.text('prod transcript'), findsOneWidget);
      expect(find.textContaining('WAV too large'), findsNothing);
    });

    testWidgets('production pickWav cancel leaves transcript empty', (
      tester,
    ) async {
      final client = _ProdClient();
      addTearDown(client.dispose);
      final original = FilePickerPlatform.instance;
      FilePickerPlatform.instance = _FakePicker();
      addTearDown(() => FilePickerPlatform.instance = original);

      await _pumpScreen(
        tester,
        _host(client: client),
      );
      await tester.tap(find.text('Pick WAV and transcribe'));
      await tester.pump();
      await tester.pump();

      expect(find.text('No WAV file picked yet.'), findsOneWidget);
      expect(client.transcribeCalls, 0);
      expect(find.byKey(const Key('speech-transcript')), findsNothing);
    });
  });

  group('synthesize and play (injected ports)', () {
    Future<_PortsFake> pumpWith(
      WidgetTester tester, {
      _PortsFake? fake,
      DaemonClient? client,
    }) async {
      final f = fake ?? _PortsFake();
      await _pumpScreen(
        tester,
        _host(
          client: client ?? FakeChatClient(),
          ports: f.build(),
        ),
      );
      return f;
    }

    testWidgets('empty test text shows validation error, no synth call', (
      tester,
    ) async {
      final fake = await pumpWith(tester);
      await tester.enterText(
        find.widgetWithText(TextField, 'Test text'),
        '   ',
      );
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();

      expect(
        find.text('Enter test text and a provider id first.'),
        findsOneWidget,
      );
      expect(fake.synthProviders, isEmpty);
      expect(fake.playedPcm, isEmpty);
    });

    testWidgets('empty provider id shows validation error', (tester) async {
      final fake = await pumpWith(tester);
      await tester.enterText(
        find.widgetWithText(TextField, 'Provider id'),
        '',
      );
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();

      expect(
        find.text('Enter test text and a provider id first.'),
        findsOneWidget,
      );
      expect(fake.synthProviders, isEmpty);
    });

    testWidgets('raw PCM reply plays at 24kHz with null voice, status shown', (
      tester,
    ) async {
      final fake = await pumpWith(tester);
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pump();

      expect(fake.synthProviders, <String>['openai-compatible-audio-speech']);
      expect(fake.synthTexts, <String>['Hello from the speech playground.']);
      expect(fake.synthVoices, <String?>[null]);
      expect(fake.playedPcm, <Uint8List>[_rawPcm]);
      expect(fake.playedRates, <int>[24000]);
      expect(find.text('Played 4 bytes of audio.'), findsOneWidget);
      expect(
        tester.widget<FilledButton>(_buttonWith('Synthesize and play')).onPressed,
        isNotNull,
      );
    });

    testWidgets('entered voice is forwarded; WAV reply keeps its rate', (
      tester,
    ) async {
      final wav = _wavBytes(<int>[100, -100], 16000);
      final fake = _PortsFake()
        ..synthReply = <String, dynamic>{'audio': base64Encode(wav)};
      await pumpWith(tester, fake: fake);
      await tester.enterText(
        find.widgetWithText(TextField, 'Provider id'),
        'kokoro-local',
      );
      await tester.enterText(
        find.widgetWithText(TextField, 'Voice (optional)'),
        'alice',
      );
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pump();

      expect(fake.synthProviders, <String>['kokoro-local']);
      expect(fake.synthVoices, <String?>['alice']);
      expect(fake.playedRates, <int>[16000]);
      expect(fake.playedPcm.single, Uint8List.fromList(<int>[100, 0, 156, 255]));
      expect(
        find.text('Played ${wav.length} bytes of audio.'),
        findsOneWidget,
      );
    });

    testWidgets('reply without audio key errors and never plays', (
      tester,
    ) async {
      final fake = _PortsFake()..synthReply = <String, dynamic>{};
      await pumpWith(tester, fake: fake);
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pump();

      expect(find.textContaining('Daemon replied without audio.'),
          findsOneWidget);
      expect(fake.playedPcm, isEmpty);
    });

    testWidgets('non-string audio value errors and never plays', (
      tester,
    ) async {
      final fake = _PortsFake()
        ..synthReply = <String, dynamic>{'audio': 42};
      await pumpWith(tester, fake: fake);
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pump();

      expect(find.textContaining('Daemon replied without audio.'),
          findsOneWidget);
      expect(fake.playedPcm, isEmpty);
    });

    testWidgets('invalid base64 audio surfaces format error and never plays', (
      tester,
    ) async {
      final fake = _PortsFake()
        ..synthReply = <String, dynamic>{'audio': '!!!not-base64!!!'};
      await pumpWith(tester, fake: fake);
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pump();

      expect(find.textContaining('FormatException'), findsOneWidget);
      expect(fake.playedPcm, isEmpty);
    });

    testWidgets('DaemonClientException shows its message verbatim', (
      tester,
    ) async {
      final fake = _PortsFake()
        ..synthError = const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'speech provider overloaded',
        );
      await pumpWith(tester, fake: fake);
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pump();

      expect(find.text('speech provider overloaded'), findsOneWidget);
      expect(find.textContaining('DaemonClientException'), findsNothing);
      expect(fake.playedPcm, isEmpty);
      expect(
        tester.widget<FilledButton>(_buttonWith('Synthesize and play')).onPressed,
        isNotNull,
      );
    });

    testWidgets('non-daemon errors show their toString', (tester) async {
      final fake = _PortsFake()..synthError = StateError('synth exploded');
      await pumpWith(tester, fake: fake);
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pump();

      expect(find.textContaining('Bad state: synth exploded'), findsOneWidget);
      expect(fake.playedPcm, isEmpty);
    });

    testWidgets('play failure surfaces error and re-enables button', (
      tester,
    ) async {
      final fake = _PortsFake()..playError = StateError('device gone');
      await pumpWith(tester, fake: fake);
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pump();

      expect(fake.playedPcm, hasLength(1));
      expect(find.textContaining('Bad state: device gone'), findsOneWidget);
      expect(find.textContaining('Played'), findsNothing);
      expect(
        tester.widget<FilledButton>(_buttonWith('Synthesize and play')).onPressed,
        isNotNull,
      );
    });

    testWidgets('busy state disables button while synth is gated', (
      tester,
    ) async {
      final gate = Completer<Map<String, dynamic>>();
      final fake = _PortsFake()..synthGate = gate;
      await pumpWith(tester, fake: fake);
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();

      expect(
        tester.widget<FilledButton>(_buttonWith('Synthesize and play')).onPressed,
        isNull,
      );
      gate.complete(<String, dynamic>{'audio': base64Encode(_rawPcm)});
      await tester.pump();
      await tester.pump();

      expect(find.text('Played 4 bytes of audio.'), findsOneWidget);
      expect(
        tester.widget<FilledButton>(_buttonWith('Synthesize and play')).onPressed,
        isNotNull,
      );
    });

    testWidgets('unmount during synth success: no setState-after-dispose', (
      tester,
    ) async {
      final gate = Completer<Map<String, dynamic>>();
      final fake = _PortsFake()..synthGate = gate;
      await pumpWith(tester, fake: fake);
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pumpWidget(const SizedBox());
      gate.complete(<String, dynamic>{'audio': base64Encode(_rawPcm)});
      await tester.pump();
      await tester.pump();

      expect(tester.takeException(), isNull);
      expect(fake.playedPcm, hasLength(1));
    });

    testWidgets('unmount during synth failure: error swallowed safely', (
      tester,
    ) async {
      final gate = Completer<Map<String, dynamic>>();
      final fake = _PortsFake()..synthGate = gate;
      await pumpWith(tester, fake: fake);
      await tester.tap(find.text('Synthesize and play'));
      await tester.pump();
      await tester.pumpWidget(const SizedBox());
      gate.completeError(StateError('late failure'));
      await tester.pump();
      await tester.pump();

      expect(tester.takeException(), isNull);
      expect(fake.playedPcm, isEmpty);
    });
  });

  group('pick WAV and transcribe (injected ports)', () {
    Future<_PortsFake> pumpWith(WidgetTester tester, _PortsFake fake) async {
      await _pumpScreen(
        tester,
        _host(
          client: FakeChatClient(),
          ports: fake.build(),
        ),
      );
      return fake;
    }

    testWidgets('cancelled pick keeps empty state, no transcribe call', (
      tester,
    ) async {
      final fake = await pumpWith(tester, _PortsFake());
      await tester.tap(find.text('Pick WAV and transcribe'));
      await tester.pump();
      await tester.pump();

      expect(find.text('No WAV file picked yet.'), findsOneWidget);
      expect(fake.transcribedBytes, isEmpty);
      expect(
        tester
            .widget<FilledButton>(_buttonWith('Pick WAV and transcribe'))
            .onPressed,
        isNotNull,
      );
    });

    testWidgets('picked file name + read-only transcript field render', (
      tester,
    ) async {
      final bytes = Uint8List.fromList(<int>[5, 6, 7]);
      final fake = _PortsFake()
        ..pickResult = SpeechAudioPick(name: 'memo.wav', bytes: bytes)
        ..transcribeResult = 'the transcript';
      await pumpWith(tester, fake);
      await tester.tap(find.text('Pick WAV and transcribe'));
      await tester.pump();
      await tester.pump();

      expect(find.text('Picked: memo.wav'), findsOneWidget);
      expect(fake.transcribedBytes, <Uint8List>[bytes]);
      final field = tester.widget<TextField>(
        find.byKey(const Key('speech-transcript')),
      );
      expect(field.controller!.text, 'the transcript');
      expect(field.readOnly, isTrue);
    });

    testWidgets('picker throwing shows error, busy reset', (tester) async {
      final fake = _PortsFake()..pickError = StateError('picker exploded');
      await pumpWith(tester, fake);
      await tester.tap(find.text('Pick WAV and transcribe'));
      await tester.pump();
      await tester.pump();

      expect(find.textContaining('Bad state: picker exploded'), findsOneWidget);
      expect(fake.transcribedBytes, isEmpty);
      expect(
        tester
            .widget<FilledButton>(_buttonWith('Pick WAV and transcribe'))
            .onPressed,
        isNotNull,
      );
    });

    testWidgets('transcribe DaemonClientException shows message, name kept', (
      tester,
    ) async {
      final fake = _PortsFake()
        ..pickResult = SpeechAudioPick(name: 'x.wav', bytes: _rawPcm)
        ..transcribeError = const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'stt provider down',
        );
      await pumpWith(tester, fake);
      await tester.tap(find.text('Pick WAV and transcribe'));
      await tester.pump();
      await tester.pump();

      expect(find.text('Picked: x.wav'), findsOneWidget);
      expect(find.text('stt provider down'), findsOneWidget);
      expect(find.byKey(const Key('speech-transcript')), findsNothing);
    });

    testWidgets('unmount during pick: transcribe never runs', (tester) async {
      final gate = Completer<SpeechAudioPick?>();
      final fake = _PortsFake()..pickGate = gate;
      await pumpWith(tester, fake);
      await tester.tap(find.text('Pick WAV and transcribe'));
      await tester.pump();
      await tester.pumpWidget(const SizedBox());
      gate.complete(SpeechAudioPick(name: 'late.wav', bytes: _rawPcm));
      await tester.pump();
      await tester.pump();

      expect(tester.takeException(), isNull);
      expect(fake.transcribedBytes, isEmpty);
    });
  });

  testWidgets('playground synthesis and WAV transcription remain usable together', (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final wav = _wavBytes([120, -230], 16000);
    final ports = _PortsFake()
      ..synthReply = {'audio': base64Encode(wav)}
      ..pickResult = SpeechAudioPick(name: 'example.wav', bytes: wav);
    await _pumpScreen(tester, _host(client: client, ports: ports.build()));
    await tester.tap(find.text('Synthesize and play'));
    await tester.pump();
    expect(ports.playedRates, [16000]);
    expect(ports.playedPcm.single, [120, 0, 26, 255]);
    expect(find.text('Played ${wav.length} bytes of audio.'), findsOneWidget);
    await tester.tap(find.text('Pick WAV and transcribe'));
    await tester.pump();
    expect(ports.transcribedBytes.single, wav);
    expect(find.text('Picked: example.wav'), findsOneWidget);
    expect(find.text('hello transcript'), findsOneWidget);
  });

  testWidgets('playground permission denial never shows capture', (tester) async {
    final client = _ProdClient()..settingsToLoad = {'activeProvider': 'whisper-local', 'inputEnabled': true};
    final mic = _PlaygroundMic()..micUnavailableReason = 'Microphone permission denied.';
    addTearDown(client.dispose);
    await _pumpScreen(tester, _host(client: client, mic: mic));
    await tester.tap(find.text('Dictate with microphone'));
    await tester.pump();
    await tester.tap(find.text('Allow once'));
    await tester.pump();
    await tester.pump();
    expect(find.text('Microphone permission denied.'), findsOneWidget);
    expect(find.text('Finish dictation'), findsNothing);
    expect(mic.stops, 1);
    expect(client.transcribeCalls, 0);
  });

  testWidgets('playground VAD retains only the speech onset and its pre-roll', (tester) async {
    final client = _ProdClient()..settingsToLoad = {
      'activeProvider': 'whisper-local', 'inputEnabled': true, 'vadThreshold': 0.6,
    };
    final mic = _PlaygroundMic();
    addTearDown(client.dispose);
    await _pumpScreen(tester, _host(client: client, mic: mic));
    await tester.tap(find.text('Dictate with microphone'));
    await tester.pump();
    await tester.tap(find.text('Allow once'));
    // Six 20 ms frames are more than the 80 ms pre-roll window.
    final silence = MicChunk(pcm16Bytes: Uint8List(640), sampleRate: 16000);
    for (var i = 0; i < 6; i++) {
      mic.chunks.add(silence);
    }
    final speech = ByteData(640);
    for (var i = 0; i < 640; i += 2) {
      speech.setInt16(i, 8000, Endian.little);
    }
    mic.chunks.add(MicChunk(pcm16Bytes: speech.buffer.asUint8List(), sampleRate: 16000));
    await tester.pump();
    expect(client.transcribeCalls, 0);
    await tester.tap(find.text('Finish dictation'));
    await tester.pump();
    await tester.pump();
    expect(client.lastTranscribeAudio, [
      for (var i = 0; i < 4; i++) ...silence.pcm16Bytes,
      ...speech.buffer.asUint8List(),
    ]);
    expect(find.text('prod transcript'), findsOneWidget);
  });

  testWidgets('unreadable hearing settings prevent playground capture', (tester) async {
    final pending = Completer<Map<String, dynamic>>();
    final client = _ProdClient()..deferredSettings = pending;
    final mic = _PlaygroundMic();
    addTearDown(client.dispose);
    await _pumpScreen(tester, _host(client: client, mic: mic));
    await tester.tap(find.text('Dictate with microphone'));
    await tester.pump();
    pending.completeError(const DaemonClientException(
      kind: DaemonFailureKind.rpc, message: 'private provider diagnostic',
    ));
    await tester.pump();
    await tester.pump();
    expect(find.text('Could not read microphone settings.'), findsOneWidget);
    expect(find.text('Allow once'), findsNothing);
    expect(find.textContaining('private provider diagnostic'), findsNothing);
    expect(mic.starts, 0);
    expect(client.transcribeCalls, 0);
  });

  testWidgets('microphone consent controls one local transcription in the playground', (tester) async {
    final client = _ProdClient()..settingsToLoad = {'activeProvider': 'whisper-local', 'inputEnabled': true};
    final mic = _PlaygroundMic();
    addTearDown(client.dispose);
    await _pumpScreen(tester, _host(client: client, mic: mic));
    expect(find.text('Synthesize and play'), findsOneWidget);
    expect(find.text('Pick WAV and transcribe'), findsOneWidget);
    expect(mic.starts, 0);
    await tester.tap(find.text('Dictate with microphone'));
    await tester.pump();
    expect(find.textContaining('local Whisper'), findsOneWidget);
    expect(find.textContaining('24 seconds from the default microphone'), findsOneWidget);
    expect(mic.starts, 0);
    await tester.tap(find.text('Allow once'));
    await tester.pump();
    expect(mic.starts, 1);
    mic.chunks.add(MicChunk(pcm16Bytes: _rawPcm, sampleRate: 16000));
    await tester.pump();
    expect(client.transcribeCalls, 0);
    await tester.tap(find.text('Finish dictation'));
    await tester.pump();
    await tester.pump();
    expect(mic.stops, 1);
    expect(client.transcribeCalls, 1);
    expect(client.lastTranscribeProvider, 'whisper-local');
    expect(client.lastTranscribeAudio, _rawPcm);
    expect(find.text('prod transcript'), findsOneWidget);
    await tester.tap(find.text('Dictate with microphone'));
    await tester.pump();
    expect(find.text('Allow once'), findsOneWidget);
    expect(mic.starts, 1);
    await tester.tap(find.text('Discard'));
    await tester.pump();
    expect(mic.starts, 1);
  });

  testWidgets('discarding a playground recording sends no audio', (tester) async {
    final client = _ProdClient()..settingsToLoad = {'activeProvider': 'whisper-local', 'inputEnabled': true};
    final mic = _PlaygroundMic();
    addTearDown(client.dispose);
    await _pumpScreen(tester, _host(client: client, mic: mic));
    await tester.tap(find.text('Dictate with microphone'));
    await tester.pump();
    await tester.tap(find.text('Allow once'));
    mic.chunks.add(MicChunk(pcm16Bytes: _rawPcm, sampleRate: 16000));
    await tester.pump();
    expect(find.text('Finish dictation'), findsOneWidget);
    await tester.tap(find.text('Discard'));
    await tester.pump();
    await tester.pump(const Duration(seconds: 31));
    expect(client.transcribeCalls, 0);
    expect(mic.stops, 1);
    expect(mic.chunks.hasListener, isFalse);
    expect(find.byKey(const Key('speech-transcript')), findsNothing);
  });

  testWidgets('retired speech providers cannot synthesize from the playground', (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final ports = _PortsFake();
    await _pumpScreen(tester, _host(client: client, ports: ports.build()));
    await tester.enterText(find.widgetWithText(TextField, 'Provider id'), 'elevenlabs:old');
    await tester.tap(find.text('Synthesize and play'));
    await tester.pump();
    expect(find.text('Choose a supported speech provider.'), findsOneWidget);
    expect(ports.synthProviders, isEmpty);
    expect(ports.playedPcm, isEmpty);
  });
}
