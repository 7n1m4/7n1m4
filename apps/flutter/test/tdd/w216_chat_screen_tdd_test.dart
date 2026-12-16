// SPDX-License-Identifier: MIT

// TDD slice W216 for chat_screen.dart. Harness conventions mirror
// chat_screen_smoke_test.dart, chat_send_mode_test.dart,
// chat_producer_test.dart and chat_early_terminal_test.dart: a
// FakeChatClient double behind an explicit onCall/typed-override surface,
// direct IconButton.onPressed invokes (real taps load the ink shader,
// which headless tests cannot decode), and sequenced token frames stamped
// by hand. The angles pinned here are the ones those files do not cover:
// wrong-session delta filtering, live seq/index dedup, speech-queue
// handoff for completed vs failed turns, emotion-cue decode validation
// and intensity clamping, mic start-throw and post-connect permission
// surfacing, the exact 350ms double-enter boundary, disconnected and
// failed-cancel sends, producer history windowing/sanitization, and the
// initial-history-failure banner.

import 'dart:async';
import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/daemon_client/stt_session_client.dart';
import 'package:anima_control/features/chat/chat_screen.dart';
import 'package:anima_control/features/speech/stt_session_controller.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:anima_control/speech/speech_intent_queue.dart';

import '../support/fakes.dart';

/// Scripted client: sequential chat.send acks (m-1, m-2, ...), a card named
/// Mira, a recording llm.complete, and switchable context/history failures.
class _W216Client extends FakeChatClient {
  final List<String> sends = <String>[];
  final List<Map<String, dynamic>?> sendPayloads =
      <Map<String, dynamic>?>[];
  int _sendSeq = 0;
  int llmCalls = 0;
  List<Map<String, dynamic>> llmMessages = <Map<String, dynamic>>[];
  String sendMode = 'enter';
  bool withCard = true;
  bool historyFails = false;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (section == 'chat') {
      return <String, dynamic>{
        'sendMode': sendMode,
        'suggestMode': 'disabled',
      };
    }
    if (section == 'cards') {
      return <String, dynamic>{'activeCardId': 'card-1'};
    }
    return <String, dynamic>{};
  }

  @override
  Future<LlmCompleteResult> llmComplete({
    required List<Map<String, dynamic>> messages,
    String? providerId,
    String? model,
    Map<String, dynamic>? schema,
    String? responseFormat,
    double? temperature,
    int? maxTokens,
    int? timeoutMs,
  }) async {
    llmCalls++;
    llmMessages = messages;
    final json = <String, dynamic>{
      'options': <Object?>[
        <String, dynamic>{'title': 'Playful', 'message': 'tell me more'},
      ],
    };
    return LlmCompleteResult(
      text: jsonEncode(json),
      json: json,
      providerId: 'daemon-picked',
      model: 'daemon-picked',
    );
  }

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (action == 'chat.send') {
      sends.add((payload?['content'] as String?) ?? '');
      sendPayloads.add(payload);
      final mid = 'm-${++_sendSeq}';
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'sessionId': 's1',
          'messageId': mid,
          'accepted': true,
        },
      );
    }
    if (action == 'settings.get') {
      final section = payload?['section'];
      final settings = <String, dynamic>{};
      if (section == 'chat') {
        settings['sendMode'] = sendMode;
        settings['suggestMode'] = 'disabled';
      }
      if (section == 'cards') settings['activeCardId'] = 'card-1';
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'settings': settings},
      );
    }
    if (action == 'cards.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'cards': withCard
              ? <Map<String, dynamic>>[
                  <String, dynamic>{'id': 'card-1', 'name': 'Mira'},
                ]
              : <Map<String, dynamic>>[],
          'truncated': false,
        },
      );
    }
    if (action == 'cards.get') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'card': <String, dynamic>{'id': 'card-1', 'name': 'Mira'},
        },
      );
    }
    if (action == 'sessions.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'sessions': <Map<String, dynamic>>[],
          'truncated': false,
        },
      );
    }
    if (action == 'chat.history') {
      if (historyFails) {
        return RpcReply(
          action: action,
          ok: false,
          error: const RpcError(
            code: 'history',
            message: 'history unavailable',
          ),
        );
      }
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'messages': <Map<String, dynamic>>[],
          'truncated': false,
        },
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  }
}

class _FailingCancelClient extends _W216Client {
  @override
  Future<bool> cancelChat(String sessionId) async {
    cancelledSessions.add(sessionId);
    return false;
  }
}

/// Dictation double mirroring `_FakeComposerDictation` in the smoke test,
/// plus start-throw and permission-reason switches.
class _FakeDictation {
  final StreamController<SttSessionState> states =
      StreamController<SttSessionState>.broadcast();
  final StreamController<SttTranscriptLine> lines =
      StreamController<SttTranscriptLine>.broadcast();
  SttSessionState current = SttSessionState.idle;
  String? reason;
  String? micReason;
  bool throwStart = false;
  int startCalls = 0;
  int stopCalls = 0;
  int disposeCalls = 0;

  ChatMicDictation get ports => ChatMicDictation(
    start: () async {
      startCalls++;
      if (throwStart) throw StateError('no device');
      current = SttSessionState.connected;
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
    dispose: () async => disposeCalls++,
  );

  Future<void> closeStreams() async {
    await states.close();
    await lines.close();
  }
}

class _FakeClock {
  DateTime current = DateTime(2025, 1, 1);
  DateTime now() => current;
  void advance(Duration by) => current = current.add(by);
}

/// A token frame carrying explicit bus stamps, which the shared fake omits.
GatewayEventFrame _sequenced({
  String messageId = 'm-1',
  required String delta,
  required int seq,
  required int index,
  bool isFinal = false,
}) {
  final frame = tokenDelta(
    sessionId: 's1',
    messageId: messageId,
    delta: delta,
    isFinal: isFinal,
  );
  frame.data['seq'] = seq;
  frame.data['index'] = index;
  return frame;
}

GatewayEventFrame _rawCue(Map<String, dynamic> data) => GatewayEventFrame(
  topic: EventTopic.emotionTag,
  rawTopic: 'emotion.tag',
  data: data,
);

Future<void> _tapMic(WidgetTester tester) async {
  tester
      .widget<IconButton>(find.byKey(const Key('chat-mic-button')))
      .onPressed!();
  await tester.pump();
  await tester.pump();
}

String _draftText(WidgetTester tester) =>
    tester.widget<TextField>(find.byType(TextField)).controller!.text;

Future<void> _pumpChat(
  WidgetTester tester,
  _W216Client client, {
  bool connected = true,
  _FakeDictation? dictation,
  SpeechIntentQueue? speechQueue,
  DateTime Function()? now,
  String? initialSessionId,
}) async {
  if (connected) client.emitStatus(DaemonConnectionState.connected);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: ChatScreen(
          client: client,
          micDictation: dictation?.ports,
          speechQueue: speechQueue,
          now: now,
          initialSessionId: initialSessionId,
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

Future<void> _sendViaButton(WidgetTester tester, String text) async {
  await tester.enterText(find.byType(TextField), text);
  tester
      .widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send))
      .onPressed!();
  await tester.pump();
  await tester.pump();
  await tester.pump();
}

Future<void> _pressEnter(WidgetTester tester) async {
  await tester.sendKeyEvent(LogicalKeyboardKey.enter);
  await tester.pumpAndSettle();
}

SpeechIntentQueue _recordingQueue(List<String> spoken) => SpeechIntentQueue(
  sink: (text, {AbortHandle? abort}) async => spoken.add(text),
);

void main() {
  testWidgets('token deltas for another session never reach the transcript', (
    tester,
  ) async {
    final client = _W216Client();
    addTearDown(client.dispose);
    await _pumpChat(tester, client);
    await _sendViaButton(tester, 'hi');
    expect(find.byIcon(Icons.stop), findsOneWidget);

    client.emitEvent(
      tokenDelta(sessionId: 's2', messageId: 'm-1', delta: 'stranger'),
    );
    await tester.pump();
    expect(find.textContaining('stranger'), findsNothing);
    expect(find.byIcon(Icons.stop), findsOneWidget);

    client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'Hello'));
    await tester.pump();
    client.emitEvent(
      tokenDelta(messageId: 'm-1', delta: '', isFinal: true),
    );
    await tester.pump();
    expect(find.text('Hello'), findsOneWidget);
    expect(find.textContaining('stranger'), findsNothing);
    expect(find.byIcon(Icons.send), findsOneWidget);
  });

  testWidgets('stale and duplicate sequenced deltas do not double text', (
    tester,
  ) async {
    final client = _W216Client();
    addTearDown(client.dispose);
    await _pumpChat(tester, client);
    await _sendViaButton(tester, 'hi');

    client.emitEvent(_sequenced(delta: 'Hel', seq: 5, index: 0));
    await tester.pump();
    expect(find.text('Hel'), findsOneWidget);

    // Same seq/index: a reconnect replay of the frame already shown.
    client.emitEvent(_sequenced(delta: 'Hel', seq: 5, index: 0));
    await tester.pump();
    // Lower seq: an older bus frame arriving late.
    client.emitEvent(_sequenced(delta: 'XXX', seq: 4, index: 0));
    await tester.pump();
    // Newer seq but a non-advancing per-turn index.
    client.emitEvent(_sequenced(delta: 'ZZZ', seq: 6, index: 0));
    await tester.pump();
    expect(find.text('Hel'), findsOneWidget);
    expect(find.textContaining('XXX'), findsNothing);
    expect(find.textContaining('ZZZ'), findsNothing);

    client.emitEvent(_sequenced(delta: 'lo', seq: 6, index: 1));
    await tester.pump();
    expect(find.text('Hello'), findsOneWidget);

    client.emitEvent(
      _sequenced(delta: '', seq: 7, index: 2, isFinal: true),
    );
    await tester.pump();
    expect(find.byIcon(Icons.send), findsOneWidget);
    expect(find.text('Hello'), findsOneWidget);
  });

  testWidgets('completed answer is spoken through the shared speech queue', (
    tester,
  ) async {
    final client = _W216Client();
    addTearDown(client.dispose);
    final spoken = <String>[];
    final queue = _recordingQueue(spoken);
    addTearDown(queue.stopAll);
    await _pumpChat(tester, client, speechQueue: queue);
    await _sendViaButton(tester, 'hi');

    client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'Hello '));
    await tester.pump();
    client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'there'));
    await tester.pump();
    expect(spoken, isEmpty);

    client.emitEvent(
      tokenDelta(
        messageId: 'm-1',
        delta: '',
        isFinal: true,
        reason: 'complete',
      ),
    );
    await tester.pump();
    await tester.pump();
    expect(spoken, <String>['Hello there']);
    expect(find.text('Hello there'), findsOneWidget);
  });

  testWidgets('a failed turn is discarded and never spoken', (tester) async {
    final client = _W216Client();
    addTearDown(client.dispose);
    final spoken = <String>[];
    final queue = _recordingQueue(spoken);
    addTearDown(queue.stopAll);
    await _pumpChat(tester, client, speechQueue: queue);
    await _sendViaButton(tester, 'hi');

    client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'Hel'));
    await tester.pump();
    expect(find.text('Hel'), findsOneWidget);

    client.emitEvent(
      tokenDelta(messageId: 'm-1', delta: '', isFinal: true, reason: 'error'),
    );
    await tester.pump();
    await tester.pump();
    expect(spoken, isEmpty);
    expect(find.text('Hel'), findsNothing);
    expect(find.text('hi'), findsOneWidget);
    expect(find.byIcon(Icons.send), findsOneWidget);
  });

  testWidgets(
    'malformed emotion cues are dropped; motion/VFX labels clamp intensity',
    (tester) async {
      final client = _W216Client()..withCard = false;
      addTearDown(client.dispose);
      await _pumpChat(tester, client);

      client.emitEvent(
        _rawCue(<String, dynamic>{
          'tag': '   ',
          'kind': 'emotion',
          'intensity': 0.5,
          'actor_id': 'a1',
          'seq': 1,
          'ts_ms': 10,
        }),
      );
      await tester.pump();
      expect(find.byKey(const Key('emotion-cue')), findsNothing);

      client.emitEvent(
        _rawCue(<String, dynamic>{
          'tag': 'happy',
          'kind': 'bogus',
          'intensity': 0.5,
          'actor_id': 'a1',
          'seq': 1,
          'ts_ms': 10,
        }),
      );
      await tester.pump();
      expect(find.byKey(const Key('emotion-cue')), findsNothing);

      client.emitEvent(
        _rawCue(<String, dynamic>{
          'tag': 'wave',
          'kind': 'motion',
          'intensity': 1.7,
          'actor_id': 'a1',
          'seq': 3,
          'ts_ms': 99,
        }),
      );
      await tester.pump();
      expect(find.text('Motion cue: wave · a1'), findsOneWidget);
      expect(find.textContaining('Intensity 100%'), findsOneWidget);
      expect(
        tester
            .widget<LinearProgressIndicator>(
              find.byType(LinearProgressIndicator),
            )
            .value,
        1.0,
      );

      client.emitEvent(
        _rawCue(<String, dynamic>{
          'tag': 'sparkle',
          'kind': 'vfx',
          'intensity': 0.25,
          'actor_id': 'a1',
          'seq': 4,
          'ts_ms': 100,
        }),
      );
      await tester.pump();
      expect(find.text('VFX cue: sparkle · a1'), findsOneWidget);
      expect(find.textContaining('Intensity 25%'), findsOneWidget);
    },
  );

  testWidgets('a throwing mic start surfaces an error and typing still works', (
    tester,
  ) async {
    final client = _W216Client();
    addTearDown(client.dispose);
    final dictation = _FakeDictation()..throwStart = true;
    addTearDown(dictation.closeStreams);
    await _pumpChat(tester, client, dictation: dictation);

    await _tapMic(tester);
    expect(dictation.startCalls, 1);
    expect(find.byKey(const Key('chat-mic-listening')), findsNothing);
    expect(find.textContaining('Microphone unavailable:'), findsOneWidget);
    expect(find.textContaining('no device'), findsOneWidget);

    await tester.enterText(find.byType(TextField), 'typed after failure');
    expect(_draftText(tester), 'typed after failure');
  });

  testWidgets('mic permission reason surfaces after a connected start', (
    tester,
  ) async {
    final client = _W216Client();
    addTearDown(client.dispose);
    final dictation = _FakeDictation()
      ..micReason = 'Permission denied for microphone';
    addTearDown(dictation.closeStreams);
    await _pumpChat(tester, client, dictation: dictation);

    await _tapMic(tester);
    expect(dictation.startCalls, 1);
    expect(find.byKey(const Key('chat-mic-listening')), findsOneWidget);
    expect(
      find.text('Permission denied for microphone'),
      findsOneWidget,
    );
    expect(find.byKey(const Key('chat-mic-error')), findsOneWidget);
  });

  testWidgets('double-enter at exactly 350ms sends', (tester) async {
    final client = _W216Client()..sendMode = 'double-enter';
    addTearDown(client.dispose);
    final clock = _FakeClock();
    await _pumpChat(tester, client, now: clock.now);
    await tester.tap(find.byType(TextField));
    await tester.pump();
    final input = tester
        .widget<TextField>(find.byType(TextField))
        .controller!;
    input.text = 'hello';

    await _pressEnter(tester);
    expect(client.sends, isEmpty);

    clock.advance(const Duration(milliseconds: 350));
    await _pressEnter(tester);
    expect(client.sends, <String>['hello']);
  });

  testWidgets('disconnected send preserves the draft and records nothing', (
    tester,
  ) async {
    final client = _W216Client();
    addTearDown(client.dispose);
    await _pumpChat(tester, client, connected: false);
    await tester.enterText(find.byType(TextField), 'hi');
    expect(find.byIcon(Icons.send), findsOneWidget);

    tester
        .widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send))
        .onPressed!();
    await tester.pump();
    await tester.pump();

    expect(client.sends, isEmpty);
    expect(client.sendPayloads, isEmpty);
    expect(_draftText(tester), 'hi');
    expect(find.text('Not connected to the daemon.'), findsOneWidget);
    expect(find.byIcon(Icons.send), findsOneWidget);
  });

  testWidgets(
    'Stop with a refused cancel restores Send, keeps the partial bubble, '
    'and shows the cancel error',
    (tester) async {
      final client = _FailingCancelClient();
      addTearDown(client.dispose);
      await _pumpChat(tester, client);
      await _sendViaButton(tester, 'hi');

      client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'Hel'));
      await tester.pump();
      expect(find.byIcon(Icons.stop), findsOneWidget);

      tester
          .widget<IconButton>(find.widgetWithIcon(IconButton, Icons.stop))
          .onPressed!();
      await tester.pump();
      await tester.pump();

      expect(client.cancelledSessions, <String>['s1']);
      expect(find.byIcon(Icons.send), findsOneWidget);
      expect(find.text('Hel'), findsOneWidget);
      expect(find.text('No active turn to cancel.'), findsOneWidget);
    },
  );

  testWidgets(
    'producer wand sees only the last six sanitized transcript entries',
    (tester) async {
      final client = _W216Client();
      addTearDown(client.dispose);
      await _pumpChat(tester, client);

      for (var i = 1; i <= 4; i++) {
        await _sendViaButton(tester, 'u$i [act$i] <|ACTOR|>word');
        client.emitEvent(tokenDelta(messageId: 'm-$i', delta: 'a$i'));
        await tester.pump();
        client.emitEvent(
          tokenDelta(
            messageId: 'm-$i',
            delta: '',
            isFinal: true,
            reason: 'complete',
          ),
        );
        await tester.pump();
        await tester.pump();
      }
      expect(client.sends, hasLength(4));

      await tester.tap(find.byKey(const Key('chat-producer-button')));
      await tester.pumpAndSettle();

      expect(client.llmCalls, 1);
      final user = client.llmMessages.singleWhere(
        (message) => message['role'] == 'user',
      );
      final content = user['content'] as String;
      expect(content, contains('User: u2 word'));
      expect(content, contains('Mira: a2'));
      expect(content, contains('User: u4 word'));
      expect(content, contains('Mira: a4'));
      expect(content, isNot(contains('User: u1')));
      expect(content, isNot(contains('Mira: a1')));
      expect(content, isNot(contains('[act')));
      expect(content, isNot(contains('<|ACTOR|>')));
    },
  );

  testWidgets(
    'initial history failure shows the banner and chat still sends',
    (tester) async {
      final client = _W216Client()..historyFails = true;
      addTearDown(client.dispose);
      await _pumpChat(tester, client, initialSessionId: 's1');

      expect(
        find.text('Chat history unavailable for this session.'),
        findsOneWidget,
      );

      await _sendViaButton(tester, 'still works');
      expect(client.sends, <String>['still works']);
      expect(find.text('still works'), findsOneWidget);
    },
  );
}
