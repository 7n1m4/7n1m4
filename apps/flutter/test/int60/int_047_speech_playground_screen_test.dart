// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for SpeechPlaygroundScreen wired to
// MockDaemonServer. Ports are injected so no network, file dialog, or audio
// device is touched; RPC error paths are driven through the mock server's
// handler override/fault injection.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';

import 'package:anima_control/features/speech/speech_playground_screen.dart';
import '../support/mock_daemon_server.dart';

Future<({WidgetTester tester, DaemonClient client, MockDaemonServer server})>
_pumpScreen(WidgetTester tester, {
  SpeechPlaygroundPorts? ports,
  bool allowActions = true,
}) async {
  final env = (await tester.runAsync(() =>
          createConnectedMockClient(allowActions: allowActions)))!;
  final client = env.client;
  final server = env.server;
  addTearDown(() {
    client.dispose();
    server.dispose();
  });

  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: SpeechPlaygroundScreen(client: client, ports: ports),
      ),
    ),
  );
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 50));
  return (tester: tester, client: client, server: server);
}

SpeechPlaygroundPorts _fakePorts({
  required Future<Map<String, dynamic>> Function({
    required String providerId,
    required String text,
    String? voice,
  }) synthesize,
  required Future<String> Function(Uint8List bytes) transcribe,
  required Future<SpeechAudioPick?> Function() pickWav,
  required List<Uint8List> played,
}) {
  return SpeechPlaygroundPorts(
    synthesize: synthesize,
    transcribe: transcribe,
    pickWav: pickWav,
    play: (bytes, {required sampleRate}) {
      played.add(bytes);
      return Future<void>.value();
    },
    disposePlayer: () => Future<void>.value(),
  );
}

void main() {
  group('SpeechPlaygroundScreen text input', () {
    testWidgets('shows default text, provider id, and voice hint', (
      WidgetTester tester,
    ) async {
      await _pumpScreen(tester);

      expect(find.text('Hello from the speech playground.'), findsOneWidget);
      expect(find.text('openai-compatible-audio-speech'), findsOneWidget);
      expect(
        find.byWidgetPredicate(
          (widget) =>
              widget is TextField &&
              widget.decoration?.hintText == 'Provider default when empty',
        ),
        findsOneWidget,
      );
    });

    testWidgets('entering provider id and voice persists in fields', (
      WidgetTester tester,
    ) async {
      await _pumpScreen(tester);

      await tester.enterText(
        find.byWidgetPredicate(
          (widget) =>
              widget is TextField &&
              widget.decoration?.labelText == 'Provider id',
        ),
        'kokoro-local',
      );
      await tester.enterText(
        find.byWidgetPredicate(
          (widget) =>
              widget is TextField &&
              widget.decoration?.labelText == 'Voice (optional)',
        ),
        'af_bella',
      );
      await tester.pump();

      expect(find.text('kokoro-local'), findsOneWidget);
      expect(find.text('af_bella'), findsOneWidget);
    });
  });

  group('SpeechPlaygroundScreen synthesize/stop controls', () {
    testWidgets('synthesize calls daemon with provider/text/voice and plays', (
      WidgetTester tester,
    ) async {
      final played = <Uint8List>[];
      final calls = <Map<String, dynamic>>[];
      await _pumpScreen(
        tester,
        ports: _fakePorts(
          synthesize: (({required providerId, required text, voice}) async {
            calls.add(<String, dynamic>{
              'providerId': providerId,
              'text': text,
              'voice': voice,
            });
            return <String, dynamic>{
              'audio': base64Encode(utf8.encode('WAV-AUDIO-BYTES')),
            };
          }),
          transcribe: (bytes) async => 'unused',
          pickWav: () async => null,
          played: played,
        ),
      );

      await tester.enterText(
        find.byWidgetPredicate(
          (widget) =>
              widget is TextField && widget.decoration?.labelText == 'Test text',
        ),
        'Hello world',
      );
      await tester.enterText(
        find.byWidgetPredicate(
          (widget) =>
              widget is TextField &&
              widget.decoration?.labelText == 'Voice (optional)',
        ),
        'af_bella',
      );
      await tester.pump();

      expect(find.byIcon(Icons.play_arrow), findsWidgets);
      await tester.tap(find.widgetWithText(FilledButton, 'Synthesize and play'));
      await tester.pump();

      expect(calls, hasLength(1));
      expect(calls.first['providerId'], 'openai-compatible-audio-speech');
      expect(calls.first['text'], 'Hello world');
      expect(calls.first['voice'], 'af_bella');
      expect(played, hasLength(1));
      expect(find.textContaining('Played 15 bytes of audio'), findsOneWidget);
      expect(find.widgetWithText(FilledButton, 'Synthesize and play'), findsOneWidget);
    });

    testWidgets('synthesize with empty text shows error and does not call', (
      WidgetTester tester,
    ) async {
      var synthesizeCalled = false;
      await _pumpScreen(
        tester,
        ports: _fakePorts(
          synthesize: (({required providerId, required text, voice}) async {
            synthesizeCalled = true;
            return <String, dynamic>{'audio': base64Encode(utf8.encode('x'))};
          }),
          transcribe: (bytes) async => 'unused',
          pickWav: () async => null,
          played: const <Uint8List>[],
        ),
      );

      await tester.enterText(
        find.byWidgetPredicate(
          (widget) =>
              widget is TextField && widget.decoration?.labelText == 'Test text',
        ),
        '',
      );
      await tester.tap(find.widgetWithText(FilledButton, 'Synthesize and play'));
      await tester.pump();

      expect(synthesizeCalled, isFalse);
      expect(
        find.text('Enter test text and a provider id first.'),
        findsOneWidget,
      );
    });

    testWidgets('synthesize disables button while busy then re-enables', (
      WidgetTester tester,
    ) async {
      final held = Completer<void>();
      await _pumpScreen(
        tester,
        ports: _fakePorts(
          synthesize: (({required providerId, required text, voice}) async {
            return held.future.then((_) => <String, dynamic>{
              'audio': base64Encode(utf8.encode('x')),
            });
          }),
          transcribe: (bytes) async => 'unused',
          pickWav: () async => null,
          played: const <Uint8List>[],
        ),
      );

      await tester.tap(find.widgetWithText(FilledButton, 'Synthesize and play'));
      await tester.pump();

      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      held.complete();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(find.widgetWithText(FilledButton, 'Synthesize and play'), findsOneWidget);
    });

    testWidgets('synthesize RPC error surfaces error text', (
      WidgetTester tester,
    ) async {
      await _pumpScreen(
        tester,
        ports: _fakePorts(
          synthesize: (({required providerId, required text, voice}) async {
            throw const DaemonClientException(
              kind: DaemonFailureKind.rpc,
              message: 'provider not admitted for speech.synthesize',
            );
          }),
          transcribe: (bytes) async => 'unused',
          pickWav: () async => null,
          played: const <Uint8List>[],
        ),
      );

      await tester.tap(find.widgetWithText(FilledButton, 'Synthesize and play'));
      await tester.pump();

      expect(
        find.textContaining('provider not admitted for speech.synthesize'),
        findsOneWidget,
      );
      expect(find.byType(CircularProgressIndicator), findsNothing);
    });

    testWidgets('mock server speech.synthesize fault surfaces RPC error', (
      WidgetTester tester,
    ) async {
      // Production ports route through the daemon client -> mock server.
      final env = (await tester.runAsync(() => createConnectedMockClient()))!;
      final client = env.client;
      final server = env.server;
      addTearDown(() {
        client.dispose();
        server.dispose();
      });

      server.failNext(
        'speech.synthesize',
        'rpc_handler_error',
        'provider not admitted',
      );

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SpeechPlaygroundScreen(
              client: client,
              ports: SpeechPlaygroundPorts.production(client),
            ),
          ),
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      await tester.tap(find.widgetWithText(FilledButton, 'Synthesize and play'));
      await tester.pump();

      expect(find.textContaining('provider not admitted'), findsOneWidget);
      expect(
        server.recordedCalls.where((c) => c.action == 'speech.synthesize'),
        hasLength(1),
      );
    });
  });

  group('SpeechPlaygroundScreen transcribe', () {
    testWidgets('pick WAV and transcribe shows transcript and picked name', (
      WidgetTester tester,
    ) async {
      await _pumpScreen(
        tester,
        ports: _fakePorts(
          synthesize: (({required providerId, required text, voice}) async {
            return <String, dynamic>{'audio': base64Encode(utf8.encode('x'))};
          }),
          transcribe: (bytes) async => 'mock transcript text',
          pickWav: () async =>
              SpeechAudioPick(name: 'sample.wav', bytes: Uint8List(0)),
          played: <Uint8List>[],
        ),
      );

      await tester.tap(
        find.widgetWithText(FilledButton, 'Pick WAV and transcribe'),
      );
      await tester.pump();

      expect(find.text('Picked: sample.wav'), findsOneWidget);
      await tester.pump();
      expect(find.byKey(const Key('speech-transcript')), findsOneWidget);
      expect(find.text('mock transcript text'), findsOneWidget);
    });

    testWidgets('transcribe error surfaces error text', (
      WidgetTester tester,
    ) async {
      await _pumpScreen(
        tester,
        ports: _fakePorts(
          synthesize: (({required providerId, required text, voice}) async {
            return <String, dynamic>{'audio': base64Encode(utf8.encode('x'))};
          }),
          transcribe: (bytes) async {
            throw const DaemonClientException(
              kind: DaemonFailureKind.rpc,
              message: 'stt unavailable',
            );
          },
          pickWav: () async =>
              SpeechAudioPick(name: 'sample.wav', bytes: Uint8List(0)),
          played: <Uint8List>[],
        ),
      );

      await tester.tap(
        find.widgetWithText(FilledButton, 'Pick WAV and transcribe'),
      );
      await tester.pump();

      expect(find.textContaining('stt unavailable'), findsOneWidget);
      expect(find.byKey(const Key('speech-transcript')), findsNothing);
    });
  });
}
