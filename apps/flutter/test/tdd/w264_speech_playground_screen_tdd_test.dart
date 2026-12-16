// SPDX-License-Identifier: MIT
//
// W264 TDD sweep for SpeechPlaygroundScreen: synthesized-playback and
// file-transcribe flows (injected ports), failure/unmount branches, and the
// production ports factory (stubbed DaemonClient verbs + fake file picker).
// Live/STT section behavior is exercised through injected stream fakes and
// one production-controller path. No network, dialog, mic, or audio device.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:cross_file/cross_file.dart';
import 'package:file_picker/file_picker.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:plugin_platform_interface/plugin_platform_interface.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/live_session_client.dart';
import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:anima_control/features/speech/live_session_controller.dart';
import 'package:anima_control/features/speech/speech_playground_screen.dart';
import 'package:anima_control/features/speech/stt_session_controller.dart';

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

class _FakeLive {
  final StreamController<LiveSessionState> states =
      StreamController<LiveSessionState>.broadcast();
  final StreamController<LiveTranscriptLine> lines =
      StreamController<LiveTranscriptLine>.broadcast();
  final List<String> sent = <String>[];
  LiveSessionState current = LiveSessionState.idle;
  String? reason;
  bool micNow = false;
  String? micReason;
  int startCalls = 0;
  int stopCalls = 0;
  int disposeCalls = 0;
  Completer<LiveSessionState>? startGate;

  LiveRelayPorts get ports => LiveRelayPorts(
    start: () async {
      startCalls++;
      final gate = startGate;
      if (gate != null) return gate.future;
      current = LiveSessionState.connected;
      states.add(current);
      return current;
    },
    stop: () async {
      stopCalls++;
      current = LiveSessionState.closed;
      micNow = false;
      states.add(current);
    },
    sendText: (text) async {
      sent.add(text);
      return true;
    },
    stateStream: states.stream,
    transcripts: lines.stream,
    unavailableReason: () => reason,
    micActive: () => micNow,
    micUnavailableReason: () => micReason,
    dispose: () async {
      disposeCalls++;
    },
  );

  Future<void> closeStreams() async {
    await states.close();
    await lines.close();
  }
}

class _FakeStt {
  final StreamController<SttSessionState> states =
      StreamController<SttSessionState>.broadcast();
  final StreamController<SttTranscriptLine> lines =
      StreamController<SttTranscriptLine>.broadcast();
  SttSessionState current = SttSessionState.idle;
  String? reason;
  bool micNow = false;
  String? micReason;
  String interim = '';
  int startCalls = 0;
  int stopCalls = 0;
  int disposeCalls = 0;

  SttSessionPorts get ports => SttSessionPorts(
    start: () async {
      startCalls++;
      current = SttSessionState.connected;
      states.add(current);
      return current;
    },
    stop: () async {
      stopCalls++;
      current = SttSessionState.closed;
      micNow = false;
      states.add(current);
    },
    stateStream: states.stream,
    transcripts: lines.stream,
    unavailableReason: () => reason,
    micActive: () => micNow,
    micUnavailableReason: () => micReason,
    interimText: () => interim,
    dispose: () async {
      disposeCalls++;
    },
  );

  Future<void> closeStreams() async {
    await states.close();
    await lines.close();
  }
}

class _ProdClient extends FakeChatClient {
  Map<String, dynamic> lastSynthArgs = <String, dynamic>{};
  Object? synthError;
  Uint8List? lastTranscribeAudio;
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
    String? model,
  }) async {
    transcribeCalls++;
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

  @override
  Stream<Uint8List> readAsByteStream() => Stream.value(bytes);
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
  LiveRelayPorts? liveRelay,
  SttSessionPorts? sttSession,
}) => MaterialApp(
  home: Scaffold(
    body: SpeechPlaygroundScreen(
      client: client,
      ports: ports,
      liveRelay: liveRelay,
      sttSession: sttSession,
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
        providerId: 'prov-1',
        text: 'say this',
        voice: 'alice',
      );
      expect(reply['audio'], base64Encode(_rawPcm));
      expect(client.lastSynthArgs, <String, dynamic>{
        'providerId': 'prov-1',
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
      final live = _FakeLive();
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      final client = _ProdClient()
        ..synthError = const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'provider not admitted',
        );
      addTearDown(client.dispose);
      await _pumpScreen(
        tester,
        _host(client: client, liveRelay: live.ports, sttSession: stt.ports),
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
      final live = _FakeLive();
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      final client = _ProdClient();
      addTearDown(client.dispose);
      final original = FilePickerPlatform.instance;
      final picker = _FakePicker()
        ..file = _PickedFile('clip.wav', Uint8List.fromList(<int>[9, 8, 7]));
      FilePickerPlatform.instance = picker;
      addTearDown(() => FilePickerPlatform.instance = original);

      await _pumpScreen(
        tester,
        _host(client: client, liveRelay: live.ports, sttSession: stt.ports),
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

    testWidgets('production pickWav cancel leaves transcript empty', (
      tester,
    ) async {
      final live = _FakeLive();
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      final client = _ProdClient();
      addTearDown(client.dispose);
      final original = FilePickerPlatform.instance;
      FilePickerPlatform.instance = _FakePicker();
      addTearDown(() => FilePickerPlatform.instance = original);

      await _pumpScreen(
        tester,
        _host(client: client, liveRelay: live.ports, sttSession: stt.ports),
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
      final live = _FakeLive();
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      await _pumpScreen(
        tester,
        _host(
          client: client ?? FakeChatClient(),
          ports: f.build(),
          liveRelay: live.ports,
          sttSession: stt.ports,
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
      final live = _FakeLive();
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      await _pumpScreen(
        tester,
        _host(
          client: FakeChatClient(),
          ports: fake.build(),
          liveRelay: live.ports,
          sttSession: stt.ports,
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

  group('live + stt sections (injected ports)', () {
    testWidgets('live whitespace send is a no-op; real send trims+clears', (
      tester,
    ) async {
      final live = _FakeLive();
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      await _pumpScreen(
        tester,
        _host(
          client: FakeChatClient(),
          ports: _PortsFake().build(),
          liveRelay: live.ports,
          sttSession: stt.ports,
        ),
      );
      await tester.tap(find.text('Start live relay'));
      await tester.pump();
      await tester.pump();
      expect(find.text('State: connected'), findsOneWidget);

      final field = find.byKey(const Key('live-relay-text'));
      await tester.enterText(field, '   ');
      await tester.tap(find.text('Send'));
      await tester.pump();
      expect(live.sent, isEmpty);
      expect(tester.widget<TextField>(field).controller!.text, '   ');

      await tester.enterText(field, '  hello relay  ');
      await tester.tap(find.text('Send'));
      await tester.pump();
      expect(live.sent, <String>['hello relay']);
      expect(tester.widget<TextField>(field).controller!.text, isEmpty);
    });

    testWidgets('connecting state flips toggle and disables send', (
      tester,
    ) async {
      final live = _FakeLive();
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      await _pumpScreen(
        tester,
        _host(
          client: FakeChatClient(),
          ports: _PortsFake().build(),
          liveRelay: live.ports,
          sttSession: stt.ports,
        ),
      );
      live.current = LiveSessionState.connecting;
      live.states.add(LiveSessionState.connecting);
      await tester.pump();
      await tester.pump();

      expect(find.text('State: connecting'), findsOneWidget);
      expect(find.text('Stop live relay'), findsOneWidget);
      expect(
        tester.widget<TextField>(
          find.byKey(const Key('live-relay-text')),
        ).enabled,
        isFalse,
      );
      expect(tester.widget<FilledButton>(_buttonWith('Send')).onPressed, isNull);
    });

    testWidgets('unavailable + mic-denied reasons render in live section', (
      tester,
    ) async {
      final live = _FakeLive()
        ..reason = 'no google key'
        ..micReason = 'Microphone permission denied.';
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      await _pumpScreen(
        tester,
        _host(
          client: FakeChatClient(),
          ports: _PortsFake().build(),
          liveRelay: live.ports,
          sttSession: stt.ports,
        ),
      );
      live.current = LiveSessionState.unavailable;
      live.states.add(LiveSessionState.unavailable);
      await tester.pump();
      await tester.pump();

      expect(find.text('State: unavailable'), findsOneWidget);
      expect(find.text('Unavailable: no google key'), findsOneWidget);
      expect(
        find.text('Microphone unavailable: Microphone permission denied.'),
        findsOneWidget,
      );
      expect(find.byIcon(Icons.mic_off), findsOneWidget);
    });

    testWidgets('stt interim/final/error render; restart clears lines', (
      tester,
    ) async {
      final live = _FakeLive();
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      await _pumpScreen(
        tester,
        _host(
          client: FakeChatClient(),
          ports: _PortsFake().build(),
          liveRelay: live.ports,
          sttSession: stt.ports,
        ),
      );
      await tester.tap(find.text('Start live transcribe'));
      await tester.pump();
      await tester.pump();
      expect(find.text('Transcribe state: connected'), findsOneWidget);

      stt.lines.add(
        const SttTranscriptLine(
          kind: SttTranscriptKind.interim,
          text: 'partial words',
        ),
      );
      await tester.pump();
      expect(find.byKey(const Key('live-transcribe-interim')), findsOneWidget);
      expect(find.text('partial words'), findsOneWidget);

      stt.lines.add(
        const SttTranscriptLine(
          kind: SttTranscriptKind.finalLine,
          text: 'final words',
        ),
      );
      await tester.pump();
      expect(find.text('final words'), findsOneWidget);
      expect(find.byKey(const Key('live-transcribe-interim')), findsNothing);

      await tester.tap(find.text('Stop live transcribe'));
      await tester.pump();
      await tester.pump();
      expect(find.text('Transcribe state: closed'), findsOneWidget);
      expect(stt.stopCalls, 1);

      await tester.tap(find.text('Start live transcribe'));
      await tester.pump();
      await tester.pump();
      expect(stt.startCalls, 2);
      expect(find.text('final words'), findsNothing);
    });

    testWidgets('stt error kind lands in unavailable reason; mic state', (
      tester,
    ) async {
      final live = _FakeLive();
      final stt = _FakeStt()..micReason = 'mic denied in test';
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      await _pumpScreen(
        tester,
        _host(
          client: FakeChatClient(),
          ports: _PortsFake().build(),
          liveRelay: live.ports,
          sttSession: stt.ports,
        ),
      );
      stt.current = SttSessionState.unavailable;
      stt.states.add(SttSessionState.unavailable);
      await tester.pump();
      stt.lines.add(
        const SttTranscriptLine(
          kind: SttTranscriptKind.error,
          text: 'provider rejected audio',
        ),
      );
      await tester.pump();

      expect(find.text('Transcribe state: unavailable'), findsOneWidget);
      expect(find.textContaining('provider rejected audio'), findsOneWidget);
      expect(
        find.text('Transcribe mic unavailable: mic denied in test'),
        findsOneWidget,
      );
    });

    testWidgets('screen dispose calls live/stt dispose exactly once', (
      tester,
    ) async {
      final live = _FakeLive();
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      await _pumpScreen(
        tester,
        _host(
          client: FakeChatClient(),
          ports: _PortsFake().build(),
          liveRelay: live.ports,
          sttSession: stt.ports,
        ),
      );
      await tester.pumpWidget(const SizedBox());
      await tester.pump();

      expect(live.disposeCalls, 1);
      expect(stt.disposeCalls, 1);
      expect(tester.takeException(), isNull);
    });

    testWidgets('unmount during live start: no setState-after-dispose', (
      tester,
    ) async {
      final live = _FakeLive()
        ..startGate = Completer<LiveSessionState>();
      final stt = _FakeStt();
      addTearDown(live.closeStreams);
      addTearDown(stt.closeStreams);
      await _pumpScreen(
        tester,
        _host(
          client: FakeChatClient(),
          ports: _PortsFake().build(),
          liveRelay: live.ports,
          sttSession: stt.ports,
        ),
      );
      await tester.tap(find.text('Start live relay'));
      await tester.pump();
      await tester.pumpWidget(const SizedBox());
      live.startGate!.complete(LiveSessionState.connected);
      await tester.pump();
      await tester.pump();

      expect(tester.takeException(), isNull);
    });
  });

  group('production live controller path', () {
    testWidgets('no injected live ports: start connects, enabled send', (
      tester,
    ) async {
      // State-only path: the production controller also wires a real
      // RecordMicInput and PcmPlayer (a real AudioPlayer). In a widget
      // test neither platform channel exists, so `AudioPlayer.stop()`
      // never completes and a send-driven frame round-trip would hang.
      // Assert only the screen's own state transitions here; the
      // controller's sendText payload shape is covered in
      // live_session_controller_test.
      final stt = _FakeStt();
      addTearDown(stt.closeStreams);
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) =>
          RpcReply(action: action, ok: true, data: <String, dynamic>{});
      await _pumpScreen(
        tester,
        _host(
          client: client,
          ports: _PortsFake().build(),
          sttSession: stt.ports,
        ),
      );

      await tester.tap(find.text('Start live relay'));
      await tester.pump();
      await tester.pump();

      expect(find.text('State: connected'), findsOneWidget);
      expect(find.text('Stop live relay'), findsOneWidget);

      final field = find.byKey(const Key('live-relay-text'));
      expect(tester.widget<TextField>(field).enabled, isTrue);
      expect(tester.widget<FilledButton>(_buttonWith('Send')).onPressed,
          isNotNull);
    });
  });
}
