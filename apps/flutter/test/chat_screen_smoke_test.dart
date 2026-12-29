// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';

import 'package:anima_control/features/chat/chat_screen.dart';
import 'package:anima_control/features/chat/chat_composer_controller.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:genui/genui.dart';

import 'support/fakes.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:anima_control/speech/speech_intent_queue.dart';

/// The real composer and recorder controller consume these input samples.
class _FakeComposerMic implements MicInput {
  late StreamController<MicChunk> chunks;
  bool started = false;
  bool stopped = false;

  @override
  Stream<MicChunk> start() {
    started = true;
    stopped = false;
    // Each recording owns its subscription. Its cleanup must complete on
    // the widget clock, not the SDK's shared root-zone broadcast future.
    chunks = StreamController<MicChunk>(
      sync: true,
      onCancel: () => Future<void>.value(),
    );
    return chunks.stream;
  }

  @override
  Future<void> stop() async {
    stopped = true;
  }
}

class _DictationClient extends FakeChatClient {
  final audio = <Map<String, dynamic>>[];
  final sent = <String>[];
  Completer<RpcReply>? pending;
  String provider = 'openai-compatible-audio-transcription:work';
  final reviews = <Map<String, dynamic>>[];
  String instance = 'work';
  int revision = 127;
  bool reject = false;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async =>
      switch (section) {
        'hearing' => {'activeProvider': provider, 'activeModel': 'custom', 'activeCustomModel': 'transcribe-1'},
        'audio-device' => {'inputEnabled': true},
        _ => {},
      };

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (action == 'providers.get_instance') {
      reviews.add(payload!);
      return RpcReply(action: action, ok: true, data: {
        'id': 'openai-compatible-audio-transcription',
        'instanceId': instance,
        'updatedAt': revision,
        'enabled': true,
        'guardedTranscription': true,
      });
    }
    if (action == 'stt.transcribe') {
      audio.add(payload!);
      if (pending != null) return pending!.future;
      if (reject) {
        return RpcReply(
          action: action,
          ok: false,
          error: const RpcError(code: 'rpc_handler_error', message: 'stt unavailable: sk-private'),
        );
      }
      return RpcReply(action: action, ok: true, data: {'text': ' hello there '});
    }
    if (action == 'chat.send') {
      sent.add(payload!['content'] as String);
      return RpcReply(action: action, ok: true, data: {
        'sessionId': 's1', 'messageId': 'm-1', 'accepted': true,
      });
    }
    return RpcReply(action: action, ok: true, data: {'sessions': [], 'cards': []});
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

Widget _hostChat(_DictationClient client, _FakeComposerMic mic, {bool visible = true}) =>
    MaterialApp(
      home: Scaffold(
        body: IndexedStack(
          index: visible ? 0 : 1,
          children: [ChatScreen(client: client, micInput: mic), const SizedBox()],
        ),
      ),
    );

Future<(_DictationClient, _FakeComposerMic)> _recordDraft(
  WidgetTester tester, {bool local = false}
) async {
  final client = _DictationClient()..emitStatus(DaemonConnectionState.connected);
  if (local) client.provider = 'whisper-local';
  final mic = _FakeComposerMic();
  addTearDown(client.dispose);
  await tester.pumpWidget(_hostChat(client, mic));
  await tester.pump();
  await tester.enterText(find.byType(TextField), 'Notes:');
  await _tapMic(tester);
  expect(mic.started, isFalse);
  expect(find.textContaining(local ? 'local Whisper' : client.provider), findsOneWidget);
  tester.widget<TextButton>(find.widgetWithText(TextButton, 'Allow once')).onPressed!();
  await tester.pump();
  expect(mic.started, isTrue);
  expect(find.byKey(const Key('chat-mic-listening')), findsNothing);
  mic.chunks.add(MicChunk(pcm16Bytes: Uint8List.fromList([1, 2, 3, 4]), sampleRate: 16000));
  await tester.pump();
  expect(find.byKey(const Key('chat-mic-listening')), findsOneWidget);
  expect(client.audio, isEmpty);
  return (client, mic);
}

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

  testWidgets('dictation appends one finished recording without sending', (tester) async {
    final (client, mic) = await _recordDraft(tester);
    expect(_draftText(tester), 'Notes:');
    await _tapMic(tester);
    expect(mic.stopped, isTrue);
    expect(client.audio.single, {
      'audio': base64Encode([1, 2, 3, 4]),
      'sample_rate': 16000,
      'providerId': 'openai-compatible-audio-transcription:work',
      'expectedProviderId': 'openai-compatible-audio-transcription:work',
      'expectedUpdatedAt': 127,
      'model': 'transcribe-1',
    });
    expect(_draftText(tester), 'Notes: hello there');
    expect(client.sent, isEmpty);
    tester.widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send)).onPressed!();
    await tester.pump();
    expect(client.sent, ['Notes: hello there']);
  });

  testWidgets('sending a finished dictation commits only the visible draft', (tester) async {
    final (client, mic) = await _recordDraft(tester);
    await _tapMic(tester);
    expect(_draftText(tester), 'Notes: hello there');
    await tester.enterText(find.byType(TextField), 'Edited: hello there');
    // A new, unfinished take must not append to or replace the reviewed text.
    await _tapMic(tester);
    tester.widget<TextButton>(find.widgetWithText(TextButton, 'Allow once')).onPressed!();
    mic.chunks.add(MicChunk(pcm16Bytes: Uint8List.fromList([9, 0]), sampleRate: 16000));
    await tester.pump();
    expect(mic.chunks.hasListener, isTrue);
    tester.widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send)).onPressed!();
    await tester.pump();
    expect(client.sent, ['Edited: hello there']);
    expect(mic.stopped, isTrue);
    expect(client.audio, hasLength(1));
    expect(mic.chunks.hasListener, isFalse);
  });

  testWidgets('local recording closes before a delayed transcript is inserted', (tester) async {
    final (client, mic) = await _recordDraft(tester, local: true);
    final pending = client.pending = Completer<RpcReply>();
    await _tapMic(tester);
    expect(mic.stopped, isTrue);
    expect(mic.chunks.hasListener, isFalse);
    expect(client.audio.single['providerId'], 'whisper-local');
    expect(client.reviews, isEmpty);
    expect(client.audio.single.containsKey('expectedProviderId'), isFalse);
    expect(client.audio.single.containsKey('expectedUpdatedAt'), isFalse);
    expect(base64Decode(client.audio.single['audio'] as String), [1, 2, 3, 4]);
    expect(_draftText(tester), 'Notes:');
    pending.complete(const RpcReply(action: 'stt.transcribe', ok: true, data: {'text': 'hello'}));
    await tester.pump();
    expect(_draftText(tester), 'Notes: hello');
    expect(find.byKey(const Key('chat-mic-listening')), findsNothing);
    expect(client.sent, isEmpty);
  });

  testWidgets('sending a typed draft cancels recording without transcription', (tester) async {
    final (client, mic) = await _recordDraft(tester);
    tester.widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send)).onPressed!();
    await tester.pump();
    expect(mic.stopped, isTrue);
    expect(client.sent, ['Notes:']);
    expect(client.audio, isEmpty);
    expect(find.byKey(const Key('chat-mic-listening')), findsNothing);
  });

  testWidgets('dispose while listening disposes the dictation surface', (tester) async {
    final (client, mic) = await _recordDraft(tester);
    await tester.pumpWidget(const SizedBox());
    await tester.pump();
    expect(mic.stopped, isTrue);
    expect(mic.chunks.hasListener, isFalse);
    expect(client.audio, isEmpty);
  });

  testWidgets('hiding the chat cancels microphone capture', (tester) async {
    final (client, mic) = await _recordDraft(tester);
    await tester.pumpWidget(_hostChat(client, mic, visible: false));
    await tester.pump();
    expect(mic.stopped, isTrue);
    expect(client.audio, isEmpty);
    await tester.pumpWidget(_hostChat(client, mic));
    expect(_draftText(tester), 'Notes:');
  });

  testWidgets('STT error surfaces as composer status and stops listening', (tester) async {
    final (client, mic) = await _recordDraft(tester);
    client.reject = true;
    await _tapMic(tester);
    expect(find.byKey(const Key('chat-mic-error')), findsOneWidget);
    expect(find.textContaining('Review the account in Hearing'), findsOneWidget);
    expect(find.textContaining('stt unavailable'), findsNothing);
    expect(find.textContaining('sk-private'), findsNothing);
    expect(mic.stopped, isTrue);
    expect(_draftText(tester), 'Notes:');
    expect(find.byKey(const Key('chat-mic-listening')), findsNothing);
  });

  testWidgets('cloud consent pins the displayed default and never retries a replacement', (tester) async {
    const family = 'openai-compatible-audio-transcription';
    final client = _DictationClient()
      ..emitStatus(DaemonConnectionState.connected)
      ..provider = family
      ..instance = '';
    final mic = _FakeComposerMic();
    addTearDown(client.dispose);
    await tester.pumpWidget(_hostChat(client, mic));
    await tester.pump();
    await tester.enterText(find.byType(TextField), 'Private notes');
    await _tapMic(tester);
    expect(client.reviews.single, {'providerId': family, 'dictationReview': true});
    expect(find.textContaining('to $family:* for transcription?'), findsOneWidget);
    expect(mic.started, isFalse);
    tester.widget<TextButton>(find.widgetWithText(TextButton, 'Allow once')).onPressed!();
    mic.chunks.add(MicChunk(pcm16Bytes: Uint8List.fromList([3, 0]), sampleRate: 16000));
    await tester.pump();
    client.instance = 'other';
    client.revision++;
    client.reject = true;
    await _tapMic(tester);
    expect(client.audio.single['providerId'], family);
    expect(client.audio.single['expectedProviderId'], '$family:*');
    expect(client.audio.single['expectedUpdatedAt'], 127);
    expect(client.reviews, hasLength(1));
    expect(mic.chunks.hasListener, isFalse);
    expect(_draftText(tester), 'Private notes');
    expect(client.sent, isEmpty);
    expect(find.textContaining('Review the account in Hearing'), findsOneWidget);
    expect(find.textContaining('sk-private'), findsNothing);
    client.reject = false;
    await _tapMic(tester);
    expect(find.textContaining('to $family:other for transcription?'), findsOneWidget);
    expect(client.reviews, hasLength(2));
    expect(client.audio, hasLength(1));
    expect(mic.chunks.hasListener, isFalse);
  });

  testWidgets('failed start surfaces the unavailable reason, stays usable', (tester) async {
    final client = _DictationClient()..provider = 'deepgram-transcription:old';
    final mic = _FakeComposerMic();
    addTearDown(client.dispose);
    await tester.pumpWidget(_hostChat(client, mic));
    await tester.pump();
    await _tapMic(tester);
    expect(find.textContaining('supported transcription provider'), findsOneWidget);
    expect(mic.started, isFalse);
    expect(client.audio, isEmpty);
    await tester.enterText(find.byType(TextField), 'still typed');
    expect(_draftText(tester), 'still typed');
  });

  testWidgets('editing and restoring the draft discards a late transcription', (tester) async {
    final (client, _) = await _recordDraft(tester);
    final pending = client.pending = Completer<RpcReply>();
    await _tapMic(tester);
    expect(client.audio, hasLength(1));
    await tester.enterText(find.byType(TextField), 'changed');
    await tester.enterText(find.byType(TextField), 'Notes:');
    pending.complete(const RpcReply(action: 'stt.transcribe', ok: true, data: {'text': 'late'}));
    await tester.pump();
    expect(_draftText(tester), 'Notes:');
    expect(client.sent, isEmpty);
  });

  testWidgets('switching sessions discards a late transcription', (tester) async {
    final (client, _) = await _recordDraft(tester);
    final pending = client.pending = Completer<RpcReply>();
    await _tapMic(tester);
    expect(client.audio, hasLength(1));
    tester.widget<IconButton>(find.byKey(const Key('chat-sessions-button'))).onPressed!();
    await tester.pump();
    tester.widget<ListTile>(find.byKey(const Key('chat-new-session'))).onTap!();
    await tester.pump();
    final draft = _draftText(tester);
    pending.complete(const RpcReply(action: 'stt.transcribe', ok: true, data: {'text': 'late'}));
    await tester.pump();
    expect(_draftText(tester), draft);
    expect(client.sent, isEmpty);
  });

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
            'activeProvider': 'openai-compatible-audio-speech:test',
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
            'activeProvider': 'openai-compatible-audio-speech:prod',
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
        expect(payload?['provider_id'], 'openai-compatible-audio-speech:prod');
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
