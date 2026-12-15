// SPDX-License-Identifier: GPL-3.0-or-later

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';

import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:anima_control/features/chat/chat_screen.dart';
import 'package:anima_control/features/chat/chat_composer_controller.dart';
import 'package:anima_control/features/speech/stt_session_controller.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:anima_control/speech/record_mic_input.dart';
import 'package:genui/genui.dart';

import 'support/fakes.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:anima_control/speech/speech_intent_queue.dart';

/// Fake mic for the composer dictation tests (playground precedent in
/// stt_session_section_test.dart).
class _FakeComposerMic implements MicInput, MicReasonProbe {
  final StreamController<MicChunk> chunks =
      StreamController<MicChunk>.broadcast();
  bool started = false;
  bool stopped = false;
  String? reason;

  @override
  String? get micUnavailableReason => reason;

  @override
  Stream<MicChunk> start() {
    started = true;
    return chunks.stream;
  }

  @override
  Future<void> stop() async {
    stopped = true;
  }
}

/// Fake dictation ports: start/stop backed by broadcast streams the test
/// drives explicitly. Mirrors `_FakeStt` in stt_session_section_test.dart.
class _FakeComposerDictation {
  final StreamController<SttSessionState> states =
      StreamController<SttSessionState>.broadcast();
  final StreamController<SttTranscriptLine> lines =
      StreamController<SttTranscriptLine>.broadcast();
  SttSessionState current = SttSessionState.idle;
  String? reason;
  bool failStart = false;
  String? micReason;
  String interim = '';
  int startCalls = 0;
  int stopCalls = 0;
  int disposeCalls = 0;

  ChatMicDictation get ports => ChatMicDictation(
    start: () async {
      startCalls++;
      if (failStart) {
        current = SttSessionState.unavailable;
        reason = 'stt disabled in test';
      } else {
        current = SttSessionState.connected;
      }
      states.add(current);
      return current;
    },
    stop: () async {
      stopCalls++;
      current = SttSessionState.closed;
      states.add(current);
    },
    stateStream: states.stream,
    transcripts: lines.stream,
    unavailableReason: () => reason,
    micActive: () => current == SttSessionState.connected,
    micUnavailableReason: () => micReason,
    interimText: () => interim,
    dispose: () async => disposeCalls++,
  );

  void emitInterim(String text) {
    interim = text;
    lines.add(SttTranscriptLine(kind: SttTranscriptKind.interim, text: text));
  }

  void emitFinal(String text) {
    interim = '';
    lines.add(SttTranscriptLine(kind: SttTranscriptKind.finalLine, text: text));
  }

  void emitError(String text) =>
      lines.add(SttTranscriptLine(kind: SttTranscriptKind.error, text: text));

  Future<void> closeStreams() async {
    await states.close();
    await lines.close();
  }
}

Future<void> _tapMic(WidgetTester tester) async {
  // Direct onPressed invoke: a real tap loads the ink shader, which cannot
  // be decoded in this headless test environment (smoke-test precedent).
  tester
      .widget<IconButton>(find.byKey(const Key('chat-mic-button')))
      .onPressed!();
  await tester.pump();
  await tester.pump();
}

String _draftText(WidgetTester tester) =>
    tester.widget<TextField>(find.byType(TextField)).controller!.text;

Widget _hostChat(FakeChatClient client, {_FakeComposerDictation? dictation}) =>
    MaterialApp(
      home: Scaffold(
        body: ChatScreen(client: client, micDictation: dictation?.ports),
      ),
    );

class _FailingCancelClient extends FakeChatClient {
  @override
  Future<bool> cancelChat(String sessionId) async => false;
}

void main() {
  group('ChatComposerController', () {
    test('empty draft never sends', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final actions = <String>[];
      client.onCall = (action, payload) {
        actions.add(action);
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      final controller = ChatComposerController(client: client);
      expect(await controller.handleSend(), isNull);
      expect(actions, isEmpty);
    });
    test('whitespace-only draft never sends and is preserved', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final actions = <String>[];
      client.onCall = (action, payload) {
        actions.add(action);
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      final controller = ChatComposerController(client: client);
      controller.input.text = '  \n\t  ';
      expect(await controller.handleSend(), isNull);
      expect(actions, isEmpty);
      expect(controller.input.text, '  \n\t  ');
      expect(controller.isComposing, isFalse);
    });
    test('a failed send restores the draft and clears composing', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) => RpcReply(
        action: action,
        ok: false,
        error: const RpcError(code: 'internal', message: 'boom'),
      );
      client.emitStatus(DaemonConnectionState.connected);
      final controller = ChatComposerController(client: client);
      controller.input.text = 'hi';
      expect(await controller.handleSend(), isNull);
      expect(controller.isComposing, isFalse);
      expect(controller.input.text, 'hi');
      expect(controller.error, 'boom');
    });
    test('the early ack keeps composing until the turn ends', () async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (action, payload) => RpcReply(
        action: action,
        ok: true,
        data: action == 'chat.send'
            ? <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'}
            : <String, dynamic>{},
      );
      client.emitStatus(DaemonConnectionState.connected);
      final controller = ChatComposerController(client: client);
      controller.input.text = 'hi';
      expect(await controller.handleSend(), 'm-1');
      expect(controller.isComposing, isTrue);
      expect(controller.input.text, '');
      expect(controller.sessionId, 's1');
      controller.finishTurn();
      expect(controller.isComposing, isFalse);
    });
    test(
      'stopGeneration clears composing and reports a failed cancel',
      () async {
        final client = FakeChatClient();
        addTearDown(client.dispose);
        client.onCall = (action, payload) => RpcReply(
          action: action,
          ok: true,
          data: action == 'chat.send'
              ? <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'}
              : <String, dynamic>{},
        );
        client.emitStatus(DaemonConnectionState.connected);
        final controller = ChatComposerController(client: client);
        controller.input.text = 'hi';
        await controller.handleSend();
        expect(await controller.stopGeneration(), isTrue);
        expect(controller.isComposing, isFalse);
        expect(client.cancelledSessions, <String>['s1']);

        final failingClient = _FailingCancelClient();
        addTearDown(failingClient.dispose);
        failingClient.emitStatus(DaemonConnectionState.connected);
        final controller2 = ChatComposerController(client: failingClient);
        controller2.input.text = 'hi';
        failingClient.onCall = (action, payload) => RpcReply(
          action: action,
          ok: true,
          data: action == 'chat.send'
              ? <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'}
              : <String, dynamic>{},
        );
        await controller2.handleSend();
        await controller2.stopGeneration();
        expect(controller2.error, 'No active turn to cancel.');
      },
    );
  });
  testWidgets('ChatScreen renders with a disconnected client', (tester) async {
    final client = DaemonClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: ChatScreen(client: client)),
      ),
    );
    await tester.pump();
    expect(find.byType(TextField), findsOneWidget);
    expect(find.byIcon(Icons.send), findsOneWidget);
  });

  testWidgets('empty message_id still yields one assistant bubble per turn', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: ChatScreen(client: client)),
      ),
    );
    await tester.pump();

    client.emitEvent(tokenDelta(delta: 'Hel'));
    await tester.pump();
    client.emitEvent(tokenDelta(delta: 'lo'));
    await tester.pump();
    client.emitEvent(tokenDelta(delta: '', isFinal: true));
    await tester.pump();

    expect(find.byType(Card), findsOneWidget);
    expect(find.text('Hello'), findsOneWidget);
    expect(find.byIcon(Icons.stop), findsNothing);
  });

  /// Pumps a screen, sends a turn, and replies with the daemon's camelCase
  /// `chat.send` ack (sessionId/messageId/accepted).
  Future<FakeChatClient> sentScreen(tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    client.onCall = (action, payload) => RpcReply(
      action: action,
      ok: true,
      data: action == 'chat.send'
          ? <String, dynamic>{
              'sessionId': 's1',
              'messageId': 'm-1',
              'accepted': true,
            }
          : <String, dynamic>{},
    );
    client.emitStatus(DaemonConnectionState.connected);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: ChatScreen(client: client)),
      ),
    );
    await tester.pump();
    await tester.enterText(find.byType(TextField), 'hi');
    // Invoke the callback directly: a real tap loads the ink shader, which
    // cannot be decoded in this headless test environment.
    tester
        .widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send))
        .onPressed!();
    await tester.pump();
    return client;
  }

  testWidgets('chat.send camelCase ack ids reach chat.cancel', (tester) async {
    final client = await sentScreen(tester);

    tester
        .widget<IconButton>(find.widgetWithIcon(IconButton, Icons.stop))
        .onPressed!();
    await tester.pump();

    expect(client.cancelledSessions, <String>['s1']);
  });

  testWidgets('early chat.send ack does not kill the Stop button', (
    tester,
  ) async {
    final client = await sentScreen(tester);

    expect(find.byIcon(Icons.stop), findsOneWidget);
    client.emitEvent(tokenDelta(delta: 'Hel'));
    await tester.pump();
    expect(find.byIcon(Icons.stop), findsOneWidget);

    // A real turn-final carries the ack's bound id; an empty-id terminal is
    // the daemon's session-level cancel echo and is dropped by design.
    client.emitEvent(tokenDelta(delta: '', messageId: 'm-1', isFinal: true));
    await tester.pump();
    expect(find.byIcon(Icons.send), findsOneWidget);
  });

  testWidgets('a real reconnect keeps the active mid-turn bubble', (
    tester,
  ) async {
    final client = await sentScreen(tester);
    client.emitEvent(tokenDelta(delta: 'Hel'));
    await tester.pump();
    client.emitEvent(tokenDelta(delta: 'lo'));
    await tester.pump();
    expect(find.text('Hello'), findsOneWidget);

    // Status is re-emitted for unrelated updates while still connected: the
    // accumulated buffer must survive so the next token appends to it.
    client.emitStatus(DaemonConnectionState.connected);
    await tester.pump();
    client.emitEvent(tokenDelta(delta: ' world'));
    await tester.pump();
    expect(find.text('Hello world'), findsOneWidget);

    // A genuine disconnect -> reconnect keeps the open turn; the daemon still streams the same message id.
    client.emitStatus(DaemonConnectionState.reconnecting);
    await tester.pump();
    client.emitStatus(DaemonConnectionState.connected);
    await tester.pump();
    expect(find.byIcon(Icons.stop), findsOneWidget);
    expect(find.text('Hello world'), findsOneWidget);
    client.emitEvent(tokenDelta(delta: '!'));
    await tester.pump();
    expect(find.text('Hello world!'), findsOneWidget);
    expect(find.text('!'), findsNothing);
  });

  testWidgets(
    'markers are hidden in the bubble but the raw turn still parses GenUI',
    (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: ChatScreen(client: client)),
        ),
      );
      await tester.pump();

      const catalogId =
          'https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json';
      const stream =
          '<|ACTOR|>{excited}\n'
          '```json\n'
          '{"version":"v0.9","createSurface":'
          '{"surfaceId":"marker-card","catalogId":"$catalogId"}}\n'
          '```\n'
          '```json\n'
          '{"version":"v0.9","updateComponents":{"surfaceId":"marker-card",'
          '"components":[{"id":"root","component":"Text",'
          '"text":"Marker widget"}]}}\n'
          '```\n';
      for (var i = 0; i < stream.length; i += 37) {
        client.emitEvent(
          tokenDelta(
            delta: stream.substring(i, (i + 37).clamp(0, stream.length)),
          ),
        );
        await tester.pump();
      }
      client.emitEvent(tokenDelta(delta: '', isFinal: true));
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 10)),
      );
      await tester.pumpAndSettle();
      await tester.pump(const Duration(milliseconds: 10));
      await tester.pumpAndSettle();

      // The unstripped stream was fed to GenUI, so the widget still renders.
      expect(find.byType(Surface), findsOneWidget);
      expect(find.text('Marker widget'), findsOneWidget);
      // Only the displayed bubble hides the marker.
      expect(find.textContaining('<|ACTOR|>'), findsNothing);
    },
  );

  testWidgets('ChatScreen unregisters its event listener on dispose', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final actions = <String, Map<String, dynamic>?>{};
    client.onCall = (action, payload) {
      actions[action] = payload;
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    client.emitStatus(DaemonConnectionState.connected);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: ChatScreen(client: client)),
      ),
    );
    await tester.pump();
    expect(client.listeners, hasLength(1));
    expect(actions['event.subscribe']?['topics'], <String>['emotion.tag']);

    await tester.pumpWidget(
      const MaterialApp(home: Scaffold(body: SizedBox())),
    );
    await tester.pump();
    expect(client.listeners, isEmpty);
    expect(actions['event.unsubscribe']?['topics'], <String>['emotion.tag']);

    // A later screen can subscribe without going deaf on a stale listener.
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: ChatScreen(client: client)),
      ),
    );
    await tester.pump();
    expect(client.listeners, hasLength(1));
  });

  // --- Composer mic dictation (T3-5b :62-A) ---
  // TS semantics: toggle dictation, interim previews inside the draft,
  // finals commit into the draft, nothing auto-sends.

  testWidgets('mic toggle starts dictation; interim previews, final commits', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final dictation = _FakeComposerDictation();
    addTearDown(dictation.closeStreams);
    await tester.pumpWidget(_hostChat(client, dictation: dictation));
    await tester.pump();
    await tester.enterText(find.byType(TextField), 'Notes:');

    await _tapMic(tester);
    expect(dictation.startCalls, 1);
    expect(find.byKey(const Key('chat-mic-listening')), findsOneWidget);

    dictation.emitInterim('hel');
    await tester.pump();
    expect(_draftText(tester), 'Notes: hel');

    dictation.emitFinal('hello');
    await tester.pump();
    expect(_draftText(tester), 'Notes: hello');

    dictation.emitInterim('wor');
    await tester.pump();
    expect(_draftText(tester), 'Notes: hello wor');

    await _tapMic(tester);
    await tester.pump();
    expect(dictation.stopCalls, 1);
    expect(_draftText(tester), 'Notes: hello wor');
    expect(find.byKey(const Key('chat-mic-listening')), findsNothing);
  });

  testWidgets('send stops dictation first and sends the dictated draft', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final sent = <String, Map<String, dynamic>?>{};
    client.onCall = (action, payload) {
      sent[action] = payload;
      return RpcReply(
        action: action,
        ok: true,
        data: action == 'chat.send'
            ? <String, dynamic>{
                'sessionId': 's1',
                'messageId': 'm-1',
                'accepted': true,
              }
            : <String, dynamic>{},
      );
    };
    client.emitStatus(DaemonConnectionState.connected);
    final dictation = _FakeComposerDictation();
    addTearDown(dictation.closeStreams);
    await tester.pumpWidget(_hostChat(client, dictation: dictation));
    await tester.pump();

    await _tapMic(tester);
    dictation.emitFinal('hello there');
    await tester.pump();
    expect(_draftText(tester), 'hello there');

    tester
        .widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send))
        .onPressed!();
    await tester.pump();
    await tester.pump();

    expect(dictation.stopCalls, 1);
    expect(sent['chat.send']?['content'], 'hello there');
  });

  testWidgets('dispose while listening disposes the dictation surface', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final dictation = _FakeComposerDictation();
    addTearDown(dictation.closeStreams);
    await tester.pumpWidget(_hostChat(client, dictation: dictation));
    await tester.pump();

    await _tapMic(tester);
    expect(find.byKey(const Key('chat-mic-listening')), findsOneWidget);

    await tester.pumpWidget(
      const MaterialApp(home: Scaffold(body: SizedBox())),
    );
    await tester.pump();
    expect(dictation.disposeCalls, 1);
  });

  testWidgets('STT error surfaces as composer status and stops listening', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final dictation = _FakeComposerDictation();
    addTearDown(dictation.closeStreams);
    await tester.pumpWidget(_hostChat(client, dictation: dictation));
    await tester.pump();

    await _tapMic(tester);
    dictation.emitError('stt blew up');
    await tester.pump();
    await tester.pump();

    expect(find.byKey(const Key('chat-mic-error')), findsOneWidget);
    expect(find.text('stt blew up'), findsOneWidget);
    expect(dictation.stopCalls, 1);
    expect(find.byKey(const Key('chat-mic-listening')), findsNothing);
  });

  testWidgets('failed start surfaces the unavailable reason, stays usable', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final dictation = _FakeComposerDictation()..failStart = true;
    addTearDown(dictation.closeStreams);
    await tester.pumpWidget(_hostChat(client, dictation: dictation));
    await tester.pump();

    await _tapMic(tester);
    expect(dictation.startCalls, 1);
    expect(find.text('stt disabled in test'), findsOneWidget);
    expect(find.byKey(const Key('chat-mic-listening')), findsNothing);
    // The composer still accepts typed input after the failed start.
    await tester.enterText(find.byType(TextField), 'still typed');
    expect(_draftText(tester), 'still typed');
  });

  testWidgets(
    'real controller forwards mic PCM to stt_session.send over fake transport',
    (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      final calls = <(String, Map<String, dynamic>?)>[];
      client.onCall = (action, payload) {
        calls.add((action, payload));
        if (action == 'stt_session.connect') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'sessionId': 'composer-stt-1',
              'providerId': 'deepgram-transcription',
              'model': 'nova-3',
            },
          );
        }
        if (action == 'chat.send') {
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'sessionId': 's1',
              'messageId': 'm-1',
              'accepted': true,
            },
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      };
      client.emitStatus(DaemonConnectionState.connected);
      final mic = _FakeComposerMic();
      addTearDown(() async => mic.chunks.close());
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ChatScreen(client: client, micInput: mic),
          ),
        ),
      );
      await tester.pump();

      await _tapMic(tester);
      await tester.pump();
      await tester.pump();
      expect(mic.started, isTrue);
      expect(calls.where((c) => c.$1 == 'stt_session.connect'), hasLength(1));
      expect(find.byKey(const Key('chat-mic-listening')), findsOneWidget);

      mic.chunks.add(
        MicChunk(
          pcm16Bytes: Uint8List.fromList(<int>[1, 2, 3, 4]),
          sampleRate: 16000,
        ),
      );
      await tester.pump();
      await tester.pump();
      expect(calls.where((c) => c.$1 == 'stt_session.send'), hasLength(1));

      client.emitEvent(
        GatewayEventFrame(
          topic: EventTopic.sttSessionFrame,
          rawTopic: EventTopic.sttSessionFrame.wireName,
          data: <String, dynamic>{
            'sessionId': 'composer-stt-1',
            'kind': 'interim',
            'text': 'hello',
            'seq': 1,
            'ts_ms': 1,
          },
        ),
      );
      await tester.pump();
      expect(_draftText(tester), 'hello');

      await _tapMic(tester);
      // Controller stop chains sub-cancel → mic.stop → close RPC → state
      // emit. Subscription-cancel futures do not settle under the widget
      // test's fake-async zone (the playground precedent awaits stop()
      // directly in a real-async test), so drain the real queue once.
      await tester.runAsync(() async {
        await Future<void>.delayed(const Duration(milliseconds: 20));
      });
      await tester.pump();
      await tester.pump();
      expect(mic.stopped, isTrue);
      expect(calls.where((c) => c.$1 == 'stt_session.close'), hasLength(1));
      expect(_draftText(tester), 'hello');
    },
  );
  _pacingGroup();
}

/// Fake-clock pacing harness: timers fire only when the test advances the
/// clock; synthesis/play are recorded instead of touching audio devices.
class _FakePacingClock {
  int nowMs = 1000000;
  final List<({int atMs, void Function() callback, bool canceled})> _timers =
      <({int atMs, void Function() callback, bool canceled})>[];

  int now() => nowMs;

  Timer schedule(Duration duration, void Function() callback) {
    final entry = (
      atMs: nowMs + duration.inMilliseconds,
      callback: callback,
      canceled: false,
    );
    _timers.add(entry);
    return _FakeTimer(() {
      final index = _timers.indexOf(entry);
      if (index >= 0) {
        _timers[index] = (
          atMs: entry.atMs,
          callback: entry.callback,
          canceled: true,
        );
      }
    });
  }

  void advance(int ms) {
    nowMs += ms;
    final due = _timers.where((t) => !t.canceled && t.atMs <= nowMs).toList();
    _timers.removeWhere((t) => !t.canceled && t.atMs <= nowMs);
    for (final timer in due) {
      timer.callback();
    }
  }
}

class _FakeTimer implements Timer {
  _FakeTimer(this._cancel);
  final void Function() _cancel;
  @override
  void cancel() => _cancel();
  @override
  bool get isActive => false;
  @override
  int get tick => 0;
}

class _FakePacingPorts {
  final _FakePacingClock clock = _FakePacingClock();
  final List<String> synthesized = <String>[];
  final List<String> played = <String>[];
  Completer<(List<int>, int)?>? synthGate;
  Completer<void>? playGate;

  ChatPacingPorts get ports => ChatPacingPorts(
    synthesize: (text) async {
      synthesized.add(text);
      final gate = synthGate;
      if (gate != null) return gate.future;
      return (<int>[1, 2, 3, 4], 24000);
    },
    play: (pcm, sampleRate, abort) async {
      played.add('played');
      final gate = playGate;
      if (gate != null) await gate.future;
    },
    nowMs: clock.now,
    scheduleTimer: clock.schedule,
  );
}

Map<String, dynamic> _pacingCard() => <String, dynamic>{
  'extensions': <String, dynamic>{
    'airi': <String, dynamic>{
      'acting': <String, dynamic>{
        'pacing': <String, dynamic>{
          'enabled': true,
          'armMinMs': 900,
          'armMaxMs': 900,
          'fillers': <Object?>[
            <String, dynamic>{
              'text': 'Hmm, let me think.',
              'category': 'generic',
              'enabled': true,
            },
          ],
        },
      },
    },
  },
};

Future<FakeChatClient> _pacingScreen(
  WidgetTester tester,
  _FakePacingPorts pacing, {
  SpeechIntentQueue? speechQueue,
}) async {
  final client = FakeChatClient();
  addTearDown(client.dispose);
  final card = _pacingCard();
  client.onCall = (action, payload) {
    if (action == 'settings.get' && payload?['section'] == 'speech') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'settings': <String, dynamic>{
            'activeProvider': 'speech-test',
            'voice': 'voice-1',
            'activeModel': 'model-1',
          },
        },
      );
    }
    if (action == 'settings.get' && payload?['section'] == 'cards') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'settings': <String, dynamic>{'activeCardId': 'card-1'},
        },
      );
    }
    if (action == 'cards.get') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'card': card},
      );
    }
    if (action == 'cards.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'cards': <Object?>[
            <String, dynamic>{'id': 'card-1', 'name': 'Nova'},
          ],
        },
      );
    }
    if (action == 'sessions.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'sessions': <Object?>[]},
      );
    }
    if (action == 'chat.send') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'sessionId': 's1',
          'messageId': 'm-1',
          'accepted': true,
        },
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  };
  client.emitStatus(DaemonConnectionState.connected);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: ChatScreen(
          client: client,
          pacingPorts: pacing.ports,
          speechQueue: speechQueue,
        ),
      ),
    ),
  );
  await tester.pump();
  await tester.pump();
  await tester.enterText(find.byType(TextField), 'hi');
  tester
      .widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send))
      .onPressed!();
  await tester.pump();
  await tester.pump();
  await tester.pump();
  await tester.pump();
  return client;
}

/// Production-path pacing: no injected ports, so the composer builds the
/// daemon-bound controller from the parsed speech settings at the first
/// paced send. [speechSettings] is the `settings/speech` payload the fake
/// client answers with; `null` keeps [includeSpeechSettings] to a bare map.
Future<({FakeChatClient client, List<Map<String, dynamic>?> synthPayloads})>
_productionPacingScreen(
  WidgetTester tester, {
  Map<String, dynamic>? speechSettings,
}) async {
  final client = FakeChatClient();
  addTearDown(client.dispose);
  final card = _pacingCard();
  final synthPayloads = <Map<String, dynamic>?>[];
  client.onCall = (action, payload) {
    if (action == 'speech.synthesize') {
      synthPayloads.add(payload);
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'audio': base64Encode(Uint8List.fromList(<int>[1, 2, 3, 4])),
          'bytes': 4,
        },
      );
    }
    if (action == 'settings.get' && payload?['section'] == 'speech') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'settings': speechSettings ?? <String, dynamic>{},
        },
      );
    }
    if (action == 'settings.get' && payload?['section'] == 'cards') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'settings': <String, dynamic>{'activeCardId': 'card-1'},
        },
      );
    }
    if (action == 'cards.get') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'card': card},
      );
    }
    if (action == 'cards.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'cards': <Object?>[
            <String, dynamic>{'id': 'card-1', 'name': 'Nova'},
          ],
        },
      );
    }
    if (action == 'sessions.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'sessions': <Object?>[]},
      );
    }
    if (action == 'chat.send') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'sessionId': 's1',
          'messageId': 'm-1',
          'accepted': true,
        },
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  };
  client.emitStatus(DaemonConnectionState.connected);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(body: ChatScreen(client: client)),
    ),
  );
  await tester.pump();
  await tester.pump();
  await tester.enterText(find.byType(TextField), 'hi');
  tester
      .widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send))
      .onPressed!();
  await tester.pump();
  await tester.pump();
  await tester.pump();
  await tester.pump();
  return (client: client, synthPayloads: synthPayloads);
}

void _pacingGroup() {
  group('thinking filler pacing (:62-C)', () {
    testWidgets('long-running turn speaks a filler before the first token', (
      tester,
    ) async {
      final pacing = _FakePacingPorts();
      final client = await _pacingScreen(tester, pacing);
      await tester.pump();
      // No TTFT history: the core arms at the 1800ms default deadline,
      // clamped by the test policy's 900ms max.
      pacing.clock.advance(900);
      await tester.pump();
      await tester.pump();
      expect(pacing.synthesized, <String>['Hmm, let me think.']);
      expect(pacing.played, hasLength(1));
      client.emitEvent(tokenDelta(delta: '', isFinal: true));
      await tester.pump();
    });

    testWidgets('fast turn never synthesizes a filler', (tester) async {
      final pacing = _FakePacingPorts();
      final client = await _pacingScreen(tester, pacing);
      client.emitEvent(tokenDelta(delta: 'Hi', messageId: 'm-1'));
      await tester.pump();
      client.emitEvent(
        tokenDelta(delta: '', messageId: 'm-1', isFinal: true),
      );
      await tester.pump();
      pacing.clock.advance(5000);
      await tester.pump();
      expect(pacing.synthesized, isEmpty);
      expect(pacing.played, isEmpty);
    });

    testWidgets('first token cancels a filler still being prepared', (
      tester,
    ) async {
      final pacing = _FakePacingPorts();
      pacing.synthGate = Completer<(List<int>, int)?>();
      final client = await _pacingScreen(tester, pacing);
      pacing.clock.advance(900);
      await tester.pump();
      expect(pacing.synthesized, hasLength(1));
      expect(pacing.played, isEmpty);
      client.emitEvent(tokenDelta(delta: 'Answer', messageId: 'm-1'));
      await tester.pump();
      pacing.synthGate!.complete((<int>[1], 24000));
      await tester.pump();
      await tester.pump();
      expect(pacing.played, isEmpty);
      client.emitEvent(
        tokenDelta(delta: '', messageId: 'm-1', isFinal: true),
      );
      await tester.pump();
    });

    testWidgets('user cancel cleans up a pending filler', (tester) async {
      final pacing = _FakePacingPorts();
      pacing.synthGate = Completer<(List<int>, int)?>();
      final client = await _pacingScreen(tester, pacing);
      pacing.clock.advance(900);
      await tester.pump();
      expect(pacing.synthesized, hasLength(1));
      tester
          .widget<IconButton>(find.widgetWithIcon(IconButton, Icons.stop))
          .onPressed!();
      await tester.pump();
      pacing.synthGate!.complete((<int>[1], 24000));
      await tester.pump();
      await tester.pump();
      expect(pacing.played, isEmpty);
      expect(client.cancelledSessions, <String>['s1']);
    });

    testWidgets('a failed turn cancels pacing without speaking', (
      tester,
    ) async {
      final pacing = _FakePacingPorts();
      final client = await _pacingScreen(tester, pacing);
      client.emitEvent(
        tokenDelta(
          delta: '',
          messageId: 'm-1',
          isFinal: true,
          reason: 'error',
        ),
      );
      await tester.pump();
      pacing.clock.advance(5000);
      await tester.pump();
      expect(pacing.synthesized, isEmpty);
      expect(pacing.played, isEmpty);
    });

    testWidgets('answer utterance waits for a playing filler', (
      tester,
    ) async {
      final pacing = _FakePacingPorts();
      pacing.playGate = Completer<void>();
      final spoken = <String>[];
      final queue = SpeechIntentQueue(
        sink: (text, {AbortHandle? abort}) async => spoken.add(text),
      );
      final client = await _pacingScreen(tester, pacing, speechQueue: queue);
      pacing.clock.advance(900);
      await tester.pump();
      await tester.pump();
      expect(pacing.played, hasLength(1));
      client.emitEvent(tokenDelta(delta: 'Hello', messageId: 'm-1'));
      await tester.pump();
      client.emitEvent(
        tokenDelta(delta: '', messageId: 'm-1', isFinal: true),
      );
      await tester.pump();
      await tester.pump();
      // Filler still playing: the answer must not have been enqueued yet.
      expect(spoken, isEmpty);
      pacing.playGate!.complete();
      await tester.pump();
      await tester.pump();
      await tester.pump();
      expect(spoken, <String>['Hello']);
    });

    testWidgets(
      'production path threads the configured provider into the synth call',
      (tester) async {
        final harness = await _productionPacingScreen(
          tester,
          speechSettings: <String, dynamic>{
            'activeProvider': 'speech-prod',
            'voice': 'voice-prod',
            'activeModel': 'model-prod',
          },
        );
        // Production pacing uses a real Timer and real DateTime.now():
        // the fake clock fires the arm timer at real +0ms and the core
        // refuses (deadline is the fixture's 900ms). Wait in real time
        // past the deadline inside runAsync, then advance the fake
        // clock so the arm callback chain runs to synthesis.
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 1200)),
        );
        await tester.pump(const Duration(seconds: 3));
        await tester.pump();
        await tester.pump();
        final payload = harness.synthPayloads.first;
        expect(payload?['provider_id'], 'speech-prod');
        expect(payload?['voice'], 'voice-prod');
        expect(payload?['model'], 'model-prod');
        expect(payload?['text'], 'Hmm, let me think.');
        harness.client.emitEvent(
          tokenDelta(delta: 'Hi', messageId: 'm-1'),
        );
        await tester.pump();
        harness.client.emitEvent(
          tokenDelta(delta: '', messageId: 'm-1', isFinal: true),
        );
        // Let the (no-op) playback settle so the abort watcher cancels.
        await tester.pump();
        await tester.pump();
      },
    );

    testWidgets('production path with no provider never synthesizes', (
      tester,
    ) async {
      final harness = await _productionPacingScreen(tester);
      await tester.pump(const Duration(seconds: 2));
      await tester.pump();
      expect(harness.synthPayloads, isEmpty);
    });
  });
}
