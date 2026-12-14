// SPDX-License-Identifier: GPL-3.0-or-later
//
// Speech playground live-relay (text) section widget test with fake ports:
// start to connected, send, stop to closed, unavailable reason shown.
// No network, no audio device, no file dialog.

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/live_session_client.dart';
import 'package:anima_control/features/speech/live_session_controller.dart';
import 'package:anima_control/features/speech/speech_playground_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/fakes.dart';

class _FakeLive {
  final StreamController<LiveSessionState> states =
      StreamController<LiveSessionState>.broadcast();
  final StreamController<LiveTranscriptLine> lines =
      StreamController<LiveTranscriptLine>.broadcast();
  final List<String> sent = <String>[];
  LiveSessionState current = LiveSessionState.idle;
  String? reason;
  bool failStart = false;
  bool micActiveNow = false;
  String? micReason;

  LiveRelayPorts get ports => LiveRelayPorts(
    start: () async {
      if (failStart) {
        current = LiveSessionState.unavailable;
        reason = 'relay disabled in test';
        states.add(current);
        return current;
      }
      current = LiveSessionState.connected;
      reason = null;
      micActiveNow = micReason == null;
      states.add(current);
      return current;
    },
    stop: () async {
      current = LiveSessionState.closed;
      micActiveNow = false;
      states.add(current);
    },
    sendText: (text) async {
      sent.add(text);
      return true;
    },
    stateStream: states.stream,
    transcripts: lines.stream,
    unavailableReason: () => reason,
    micActive: () => micActiveNow,
    micUnavailableReason: () => micReason,
  );

  void emitTranscript(String role, String text) =>
      lines.add(LiveTranscriptLine(role: role, text: text));
}

SpeechPlaygroundPorts _fakePorts() => SpeechPlaygroundPorts(
  synthesize: ({required providerId, required text, voice}) async =>
      <String, dynamic>{},
  transcribe: (bytes) async => '',
  pickWav: () async => null,
  play: (bytes, {required sampleRate}) async {},
);

Widget _host(_FakeLive live) => MaterialApp(
  home: Scaffold(
    body: SpeechPlaygroundScreen(
      client: FakeChatClient(),
      ports: _fakePorts(),
      liveRelay: live.ports,
    ),
  ),
);

void main() {
  testWidgets('shows live relay section, start connects, send, stop closes', (
    tester,
  ) async {
    final live = _FakeLive();
    addTearDown(() async {
      await live.states.close();
      await live.lines.close();
    });
    await tester.pumpWidget(_host(live));
    await tester.pump();

    expect(find.text('Live relay (voice + text)'), findsOneWidget);
    expect(find.text('State: idle'), findsOneWidget);
    expect(find.text('Start live relay'), findsOneWidget);
    expect(find.byIcon(Icons.mic_off), findsOneWidget);
    expect(find.text('Microphone idle'), findsOneWidget);
    await tester.tap(find.text('Start live relay'));
    await tester.pump();
    await tester.pump();

    expect(find.text('State: connected'), findsOneWidget);
    expect(find.text('Stop live relay'), findsOneWidget);
    expect(find.byIcon(Icons.mic), findsOneWidget);
    expect(find.text('Microphone capturing'), findsOneWidget);

    live.emitTranscript('assistant', 'hello from relay');
    await tester.pump();
    final field = find.byKey(const Key('live-relay-text'));
    expect(field, findsOneWidget);
    await tester.enterText(field, 'hi relay');
    await tester.drag(find.byType(ListView), const Offset(0, -600));
    await tester.pump();
    await tester.tap(find.text('Send'));
    await tester.pump();
    expect(live.sent, <String>['hi relay']);
    expect(find.textContaining('assistant: hello from relay'), findsOneWidget);

    await tester.tap(find.text('Stop live relay'));
    await tester.pump();
    await tester.pump();

    expect(find.text('State: closed'), findsOneWidget);
    expect(find.text('Start live relay'), findsOneWidget);
  });

  testWidgets('unavailable reason is shown after failed start', (tester) async {
    final live = _FakeLive()..failStart = true;
    addTearDown(() async {
      await live.states.close();
      await live.lines.close();
    });
    await tester.pumpWidget(_host(live));
    await tester.pump();

    await tester.tap(find.text('Start live relay'));
    await tester.pump();
    await tester.pump();

    expect(find.text('State: unavailable'), findsOneWidget);
    expect(
      find.textContaining('Unavailable: relay disabled in test'),
      findsOneWidget,
    );
  });

  testWidgets('Reconnect restores live controls after unavailable', (
    tester,
  ) async {
    // Keep the entire relay section built through the error banner's reflow.
    await tester.binding.setSurfaceSize(const Size(800, 1200));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    final live = _FakeLive()..failStart = true;
    addTearDown(() async {
      await live.states.close();
      await live.lines.close();
    });
    await tester.pumpWidget(_host(live));
    await tester.pump();

    await tester.tap(find.text('Start live relay'));
    await tester.pump();
    await tester.pump();
    expect(find.text('State: unavailable'), findsOneWidget);
    expect(find.text('Start live relay'), findsOneWidget);
    final send = find.ancestor(
      of: find.text('Send'),
      matching: find.bySubtype<FilledButton>(),
    );
    expect(tester.widget<FilledButton>(send).onPressed, isNull);

    live.failStart = false;
    await tester.tap(find.text('Start live relay'));
    await tester.pump();
    await tester.pump();

    expect(find.text('State: connected'), findsOneWidget);
    expect(find.text('State: unavailable'), findsNothing);
    expect(find.textContaining('Unavailable: relay disabled in test'), findsNothing);
    expect(find.text('Stop live relay'), findsOneWidget);
    expect(find.byIcon(Icons.mic), findsOneWidget);
    expect(find.text('Microphone capturing'), findsOneWidget);
    expect(tester.widget<FilledButton>(send).onPressed, isNotNull);
    await tester.enterText(find.byKey(const Key('live-relay-text')), 'back');
    await tester.tap(send);
    await tester.pump();
    expect(live.sent, ['back']);
  });

  testWidgets('existing playground synth/transcribe controls still render', (
    tester,
  ) async {
    final live = _FakeLive();
    addTearDown(() async {
      await live.states.close();
      await live.lines.close();
    });
    await tester.pumpWidget(_host(live));
    await tester.pump();

    expect(find.text('Synthesize and play'), findsOneWidget);
    expect(find.text('Pick WAV and transcribe'), findsOneWidget);
    expect(find.text('Live relay (voice + text)'), findsOneWidget);
    // Silence unused-import lint for typed_data helpers in fakes file.
    expect(Uint8List(0), isEmpty);
  });

  testWidgets('mic permission denied shows the reason, no fake capture', (
    tester,
  ) async {
    final live = _FakeLive()..micReason = 'Microphone permission denied.';
    addTearDown(() async {
      await live.states.close();
      await live.lines.close();
    });
    await tester.pumpWidget(_host(live));
    await tester.pump();

    await tester.tap(find.text('Start live relay'));
    await tester.pump();
    await tester.pump();

    expect(find.text('State: connected'), findsOneWidget);
    expect(find.byIcon(Icons.mic_off), findsOneWidget);
    expect(
      find.textContaining(
        'Microphone unavailable: Microphone permission denied.',
      ),
      findsOneWidget,
    );
    expect(find.text('Microphone capturing'), findsNothing);
  });
}
