// SPDX-License-Identifier: MIT

// Producer v1 consumer parity: daemon `suggestMode` drives manual
// suggestion triggers (keyboard + wand) in the chat composer. The 350 ms
// double-Enter window uses an injected clock; generation goes through the
// daemon `llm.complete` verb with no provider/model hints. Choice taps fill
// the draft, never auto-send; dismiss/send/session switch clears the panel.

import 'dart:async';
import 'dart:convert';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/legacy/settings/chat_values.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_composer_controller.dart';
import 'package:anima_control/features/chat/chat_screen.dart';
import 'package:anima_control/legacy/chat/producer_suggestions.dart';

import 'support/fakes.dart';

class _FakeClock {
  DateTime current = DateTime(2025, 1, 1);

  DateTime now() => current;

  void advance(Duration by) => current = current.add(by);
}

/// Scripted chat client: records chat.send contents and llm.complete
/// payloads, serves the configured send/suggest modes, and can hold an
/// llm.complete reply pending behind [llmGate].
class _ProducerClient extends FakeChatClient {
  String sendMode = 'enter';
  String suggestMode = 'disabled';
  bool suggestModePresent = true;

  final List<String> sends = <String>[];
  final List<Map<String, dynamic>?> llmPayloads = <Map<String, dynamic>?>[];
  int llmCalls = 0;
  Completer<RpcReply>? llmGate;
  Completer<RpcReply>? sendGate;
  Object? llmErrorReply;
  Map<String, dynamic>? llmJson;
  bool sessionsListed = false;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (section == 'chat') {
      return <String, dynamic>{
        'sendMode': sendMode,
        if (suggestModePresent) 'suggestMode': suggestMode,
      };
    }
    if (section == 'cards') {
      return <String, dynamic>{'activeCardId': 'card-1'};
    }
    return <String, dynamic>{};
  }

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async {
    return <String, dynamic>{'id': id, 'name': 'Mira'};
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
    llmPayloads.add(<String, dynamic>{
      'messages': messages,
      if (providerId != null) 'providerId': providerId,
      if (model != null) 'model': model,
      if (schema != null) 'schema': schema,
      if (responseFormat != null) 'responseFormat': responseFormat,
      if (temperature != null) 'temperature': temperature,
      if (maxTokens != null) 'maxTokens': maxTokens,
      if (timeoutMs != null) 'timeoutMs': timeoutMs,
    });
    final gate = llmGate;
    if (gate != null) {
      final reply = await gate.future;
      return _llmResultFromReply(reply);
    }
    if (llmErrorReply != null) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'raw daemon detail must not surface',
        code: 'provider_unavailable',
      );
    }
    final json =
        llmJson ??
        <String, dynamic>{
          'options': <Object?>[
            <String, dynamic>{'title': 'Playful', 'message': 'tell me more'},
            <String, dynamic>{'title': 'Bold', 'message': 'let us go'},
          ],
        };
    return LlmCompleteResult(
      text: jsonEncode(json),
      json: json,
      providerId: 'daemon-picked',
      model: 'daemon-picked',
    );
  }

  LlmCompleteResult _llmResultFromReply(RpcReply reply) {
    if (!reply.ok || reply.data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'raw daemon detail must not surface',
      );
    }
    final data = reply.data as Map<String, dynamic>;
    return LlmCompleteResult(
      text: (data['text'] as String?) ?? '',
      json: data['json'],
      providerId: (data['providerId'] as String?) ?? 'p',
      model: (data['model'] as String?) ?? 'm',
    );
  }

  /// Synchronous RPC replies for `call` (the `onCall` surface). `llm.complete`
  /// is handled by the typed override above and never reaches here.
  RpcReply _handleCall(String action, Map<String, dynamic>? payload) {
    if (action == 'settings.get') {
      final section = payload?['section'];
      final settings = <String, dynamic>{};
      if (section == 'chat') {
        settings['sendMode'] = sendMode;
        if (suggestModePresent) settings['suggestMode'] = suggestMode;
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
          'cards': <Map<String, dynamic>>[
            <String, dynamic>{'id': 'card-1', 'name': 'Mira'},
          ],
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
      sessionsListed = true;
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'sessions': <Map<String, dynamic>>[
            <String, dynamic>{'id': 's1', 'title': 'First session'},
            <String, dynamic>{'id': 's2', 'title': 'Second session'},
          ],
        },
      );
    }
    if (action == 'sessions.activate') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'ok': true},
      );
    }
    if (action == 'chat.history') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'messages': <Map<String, dynamic>>[
            <String, dynamic>{
              'role': 'user',
              'content': 'earlier question',
              'createdAt': 20,
              'rowId': 7,
            },
            <String, dynamic>{
              'role': 'assistant',
              'content': 'earlier answer',
              'createdAt': 21,
              'rowId': 8,
            },
          ],
          'truncated': false,
        },
      );
    }
    if (action == 'chat.send') {
      sends.add((payload?['content'] as String?) ?? '');
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  }

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (action == 'chat.send') {
      final held = sendGate;
      if (held != null) return held.future;
    }
    final handler = onCall;
    if (handler != null) return handler(action, payload);
    return _handleCall(action, payload);
  }
}

Future<TextEditingController> _pump(
  WidgetTester tester,
  _ProducerClient client, {
  DateTime Function()? now,
  String? initialSessionId,
}) async {
  client.onCall = client._handleCall;
  client.emitStatus(DaemonConnectionState.connected);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: ChatScreen(
          client: client,
          now: now,
          initialSessionId: initialSessionId,
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
  await tester.tap(find.byType(TextField));
  await tester.pump();
  return tester.widget<TextField>(find.byType(TextField)).controller!;
}

Future<void> _focusComposer(WidgetTester tester) async {
  await tester.tap(find.byType(TextField));
  await tester.pump();
}

Future<void> _enter(
  WidgetTester tester, {
  Set<LogicalKeyboardKey> modifiers = const <LogicalKeyboardKey>{},
}) async {
  for (final key in modifiers) {
    await tester.sendKeyDownEvent(key);
  }
  await tester.sendKeyEvent(LogicalKeyboardKey.enter);
  for (final key in modifiers) {
    await tester.sendKeyUpEvent(key);
  }
  // The loading spinner animates indefinitely, so pumpAndSettle would time
  // out; a couple of frames are enough for sync replies to land.
  await tester.pump();
  await tester.pump();
}

Future<void> _tapWand(WidgetTester tester) async {
  await tester.tap(find.byKey(const Key('chat-producer-button')));
  await tester.pumpAndSettle();
}

void main() {
  test(
    'suggestMode reads the daemon verb with double-enter fallback',
    () async {
      final client = _ProducerClient();
      addTearDown(client.dispose);
      final controller = ChatComposerController(client: client);
      addTearDown(controller.dispose);

      expect(controller.suggestMode, 'double-enter');
      for (final mode in chatSuggestModes) {
        client.suggestMode = mode;
        await controller.loadContextSettings();
        expect(controller.suggestMode, mode);
      }
      client.suggestMode = 'nonsense';
      await controller.loadContextSettings();
      expect(controller.suggestMode, 'double-enter');
      client.suggestModePresent = false;
      await controller.loadContextSettings();
      expect(controller.suggestMode, 'double-enter');
    },
  );

  testWidgets('enter suggest mode: plain Enter suggests, draft cleared on '
      'success, choices render', (tester) async {
    final client = _ProducerClient()
      ..sendMode = 'ctrl-enter'
      ..suggestMode = 'enter';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'something warm';

    await _enter(tester);

    expect(client.sends, isEmpty);
    expect(client.llmCalls, 1);
    expect(input.text, '');
    expect(find.byKey(const Key('chat-producer-panel')), findsOneWidget);
    expect(find.byKey(const Key('chat-producer-choice-0')), findsOneWidget);
    expect(find.text('Playful'), findsOneWidget);
    expect(find.text('tell me more'), findsWidgets);
  });

  testWidgets('wand payload: system+user messages, schema, responseFormat, '
      'timeout, no provider/model hints', (tester) async {
    final client = _ProducerClient()
      ..suggestMode = 'disabled'
      ..sendMode = 'enter';
    addTearDown(client.dispose);
    final input = await _pump(tester, client);
    // Seed the transcript through the real send path: a user bubble plus a
    // completed assistant delta, so history replay is not involved.
    input.text = 'earlier question';
    await _enter(tester);
    expect(client.sends, <String>['earlier question']);
    client.emitEvent(
      tokenDelta(
        sessionId: 's1',
        messageId: 'm-1',
        delta: 'earlier answer',
        isFinal: true,
        reason: 'complete',
      ),
    );
    await tester.pumpAndSettle();
    await _focusComposer(tester);
    input.text = 'guidance words';

    await _tapWand(tester);

    expect(client.llmCalls, 1);
    final payload = client.llmPayloads.single!;
    expect(payload.containsKey('providerId'), isFalse);
    expect(payload.containsKey('model'), isFalse);
    expect(payload.containsKey('maxTokens'), isFalse);
    expect(payload.containsKey('temperature'), isFalse);
    expect(payload['responseFormat'], 'json');
    expect(payload['timeoutMs'], 30000);
    expect(payload['schema'], producerResponseSchema());
    final messages = (payload['messages'] as List).cast<Map<String, dynamic>>();
    expect(messages, hasLength(2));
    expect(messages[0]['role'], 'system');
    expect(messages[0]['content'], contains('chatting with Mira.'));
    expect(
      messages[0]['content'],
      contains('The user wants suggestions that feel like: "guidance words"'),
    );
    expect(messages[1]['role'], 'user');
    expect(
      messages[1]['content'],
      'Here is the conversation history so far:\n'
      'User: earlier question\n'
      'Mira: earlier answer\n\n'
      'Generate 2 options for what the User could say next.',
    );
    expect(input.text, '');
  });

  testWidgets('draft preserved while pending, cleared only on success, '
      'typed-over draft survives', (tester) async {
    final client = _ProducerClient()..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'first guidance';

    final gate = Completer<RpcReply>();
    client.llmGate = gate;
    await tester.tap(find.byKey(const Key('chat-producer-button')));
    await tester.pump();
    expect(input.text, 'first guidance');
    expect(find.byKey(const Key('chat-producer-loading')), findsOneWidget);

    // Type over the draft while in flight: success must not wipe it.
    input.text = 'typed while waiting';
    gate.complete(
      const RpcReply(
        action: 'llm.complete',
        ok: true,
        data: <String, dynamic>{
          'text': '{"options":[{"title":"A","message":"one"}]}',
          'json': <String, dynamic>{
            'options': <Object?>[
              <String, dynamic>{'title': 'A', 'message': 'one'},
            ],
          },
          'providerId': 'p',
          'model': 'm',
        },
      ),
    );
    await tester.pumpAndSettle();
    expect(input.text, 'typed while waiting');
    expect(find.byKey(const Key('chat-producer-choice-0')), findsOneWidget);
  });

  testWidgets('choice tap fills the draft without sending; panel stays', (
    tester,
  ) async {
    final client = _ProducerClient()..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'hint';
    await _tapWand(tester);
    expect(find.byKey(const Key('chat-producer-choice-1')), findsOneWidget);

    await tester.tap(find.byKey(const Key('chat-producer-choice-1')));
    await tester.pump();
    expect(input.text, 'let us go');
    expect(client.sends, isEmpty);
    expect(find.byKey(const Key('chat-producer-panel')), findsOneWidget);
  });

  testWidgets('wand on empty draft generates without guidance', (tester) async {
    final client = _ProducerClient()..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    expect(input.text, '');

    await _tapWand(tester);

    expect(client.llmCalls, 1);
    final messages = (client.llmPayloads.single!['messages'] as List)
        .cast<Map<String, dynamic>>();
    expect(
      messages[0]['content'],
      isNot(contains('wants suggestions that feel like')),
    );
    expect(find.byKey(const Key('chat-producer-choice-0')), findsOneWidget);
  });

  testWidgets('ctrl-enter suggest: Ctrl and Meta trigger, plain does not', (
    tester,
  ) async {
    final client = _ProducerClient()
      ..sendMode = 'ctrl-enter'
      ..suggestMode = 'ctrl-enter';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'seed';

    // Plain Enter matches neither ctrl-enter suggest nor ctrl-enter send.
    await _enter(tester);
    expect(client.sends, isEmpty);
    expect(client.llmCalls, 0);

    await _focusComposer(tester);
    await _enter(
      tester,
      modifiers: <LogicalKeyboardKey>{LogicalKeyboardKey.controlLeft},
    );
    expect(client.llmCalls, 1);
    expect(client.sends, isEmpty);

    await _tapWand(tester); // dismiss panel
    await _focusComposer(tester);
    input.text = 'seed three';
    await _enter(
      tester,
      modifiers: <LogicalKeyboardKey>{LogicalKeyboardKey.metaLeft},
    );
    expect(client.llmCalls, 2);
  });

  testWidgets('double-enter suggest: 349ms suggests, 351ms falls through', (
    tester,
  ) async {
    final clock = _FakeClock();
    final client = _ProducerClient()
      ..sendMode = 'ctrl-enter'
      ..suggestMode = 'double-enter';
    addTearDown(client.dispose);
    final input = await _pump(
      tester,
      client,
      now: clock.now,
      initialSessionId: 's1',
    );
    input.text = 'seed';

    await _enter(tester);
    expect(client.llmCalls, 0);
    clock.advance(const Duration(milliseconds: 349));
    await _enter(tester);
    expect(client.llmCalls, 1);
    expect(client.sends, isEmpty);

    await _tapWand(tester); // dismiss
    await _focusComposer(tester);
    input.text = 'seed again';
    clock.advance(const Duration(milliseconds: 1000));
    await _enter(tester);
    expect(client.llmCalls, 1);
    clock.advance(const Duration(milliseconds: 351));
    await _enter(tester);
    expect(client.llmCalls, 1);
    expect(client.sends, isEmpty);
  });

  testWidgets('disabled suggest never triggers from the keyboard', (
    tester,
  ) async {
    final client = _ProducerClient()
      ..sendMode = 'double-enter'
      ..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'seed';

    await _enter(tester);
    await _focusComposer(tester);
    await _enter(
      tester,
      modifiers: <LogicalKeyboardKey>{LogicalKeyboardKey.controlLeft},
    );
    expect(client.llmCalls, 0);
    expect(client.sends, isEmpty);
  });

  testWidgets('keyboard suggest with empty draft is a consumed no-op', (
    tester,
  ) async {
    final client = _ProducerClient()
      ..sendMode = 'ctrl-enter'
      ..suggestMode = 'enter';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = '   ';

    await _enter(tester);
    expect(client.llmCalls, 0);
    expect(client.sends, isEmpty);
    expect(input.text, '   ');
  });

  testWidgets('Shift+Enter and IME Enter never suggest', (tester) async {
    final client = _ProducerClient()
      ..sendMode = 'ctrl-enter'
      ..suggestMode = 'enter';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'draft';

    await _enter(
      tester,
      modifiers: <LogicalKeyboardKey>{LogicalKeyboardKey.shiftLeft},
    );
    expect(client.llmCalls, 0);

    input.value = input.value.copyWith(
      text: 'draft',
      composing: const TextRange(start: 0, end: 5),
      selection: const TextSelection.collapsed(offset: 5),
    );
    await tester.pump();
    await _enter(tester);
    expect(client.llmCalls, 0);
    expect(client.sends, isEmpty);
  });

  testWidgets('suggest wins over send on the second double-Enter', (
    tester,
  ) async {
    final client = _ProducerClient()
      ..sendMode = 'double-enter'
      ..suggestMode = 'double-enter';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'seed';

    await _enter(tester);
    await _enter(tester);
    expect(client.llmCalls, 1);
    expect(client.sends, isEmpty);
  });

  testWidgets('enter suggest resets the send double-Enter window', (
    tester,
  ) async {
    final client = _ProducerClient()
      ..sendMode = 'double-enter'
      ..suggestMode = 'enter';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'seed';

    // First plain Enter suggests (and must clear any send window).
    await _enter(tester);
    expect(client.llmCalls, 1);
    expect(client.sends, isEmpty);
    await _tapWand(tester); // dismiss panel; draft was cleared on success

    // A single plain Enter afterwards must not inherit a send window.
    input.text = 'next';
    await _enter(tester);
    // Suggest mode 'enter' fires again instead of sending.
    expect(client.llmCalls, 2);
    expect(client.sends, isEmpty);
  });

  testWidgets('duplicate trigger while loading calls llm.complete once', (
    tester,
  ) async {
    final client = _ProducerClient()
      ..sendMode = 'ctrl-enter'
      ..suggestMode = 'enter';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'seed';

    final gate = Completer<RpcReply>();
    client.llmGate = gate;
    await _enter(tester);
    expect(client.llmCalls, 1);
    await _enter(tester);
    expect(client.llmCalls, 1);

    gate.complete(
      const RpcReply(
        action: 'llm.complete',
        ok: true,
        data: <String, dynamic>{
          'text': '{}',
          'json': <String, dynamic>{
            'options': <Object?>[
              <String, dynamic>{'title': 'A', 'message': 'one'},
            ],
          },
          'providerId': 'p',
          'model': 'm',
        },
      ),
    );
    await tester.pumpAndSettle();
  });

  testWidgets('dismiss during loading discards the late result', (
    tester,
  ) async {
    final client = _ProducerClient()..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'keep me';

    Future<Completer<RpcReply>> dismissPending() async {
      final gate = Completer<RpcReply>();
      client.llmGate = gate;
      await tester.tap(find.byKey(const Key('chat-producer-button')));
      await tester.pump();
      expect(find.byKey(const Key('chat-producer-loading')), findsOneWidget);

      await tester.tap(find.byKey(const Key('chat-producer-dismiss')));
      await tester.pump();
      expect(find.byKey(const Key('chat-producer-panel')), findsNothing);
      return gate;
    }

    final gate = await dismissPending();
    gate.complete(
      const RpcReply(
        action: 'llm.complete',
        ok: true,
        data: <String, dynamic>{
          'text': '{}',
          'json': <String, dynamic>{
            'options': <Object?>[
              <String, dynamic>{'title': 'A', 'message': 'late'},
            ],
          },
          'providerId': 'p',
          'model': 'm',
        },
      ),
    );
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('chat-producer-panel')), findsNothing);
    expect(input.text, 'keep me');

    final failed = await dismissPending();
    expect(client.llmCalls, 2);
    input.text = 'edited after dismissal';
    failed.complete(const RpcReply(action: 'llm.complete', ok: false));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('chat-producer-panel')), findsNothing);
    expect(find.byKey(const Key('chat-producer-error')), findsNothing);
    expect(input.text, 'edited after dismissal');
    expect(client.sends, isEmpty);
  });

  testWidgets('malformed response shows the fixed safe error, draft intact', (
    tester,
  ) async {
    final client = _ProducerClient()
      ..suggestMode = 'disabled'
      ..llmJson = <String, dynamic>{'options': <Object?>[]};
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'keep this draft';

    await _tapWand(tester);

    expect(find.byKey(const Key('chat-producer-error')), findsOneWidget);
    expect(find.text(producerErrorMessage), findsOneWidget);
    expect(input.text, 'keep this draft');
    expect(client.sends, isEmpty);
  });

  testWidgets('RPC error shows the fixed safe error, draft intact', (
    tester,
  ) async {
    final client = _ProducerClient()
      ..suggestMode = 'disabled'
      ..llmErrorReply = 'err';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'keep this draft';

    await _tapWand(tester);

    expect(find.text(producerErrorMessage), findsOneWidget);
    expect(find.textContaining('raw daemon detail'), findsNothing);
    expect(input.text, 'keep this draft');
  });

  testWidgets('retry re-runs with the same guidance after a failure', (
    tester,
  ) async {
    final client = _ProducerClient()..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'warm guidance';

    client.llmErrorReply = 'err';
    await _tapWand(tester);
    expect(client.llmCalls, 1);
    expect(find.byKey(const Key('chat-producer-retry')), findsOneWidget);

    client.llmErrorReply = null;
    await tester.tap(find.byKey(const Key('chat-producer-retry')));
    await tester.pumpAndSettle();
    expect(client.llmCalls, 2);
    final retryMessages = (client.llmPayloads[1]!['messages'] as List)
        .cast<Map<String, dynamic>>();
    expect(
      retryMessages[0]['content'],
      contains('The user wants suggestions that feel like: "warm guidance"'),
    );
    expect(find.byKey(const Key('chat-producer-choice-0')), findsOneWidget);
    expect(input.text, '');
  });

  testWidgets('retry with an edited draft sends the last guidance but keeps '
      'the edited draft', (tester) async {
    final client = _ProducerClient()..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'warm guidance';

    client.llmErrorReply = 'err';
    await _tapWand(tester);
    expect(client.llmCalls, 1);
    expect(find.byKey(const Key('chat-producer-retry')), findsOneWidget);
    expect(input.text, 'warm guidance');

    // The user replaces the draft before retrying: the retry must still
    // send the old guidance, and success must not clear the new text.
    input.text = 'my own draft';
    client.llmErrorReply = null;
    await tester.tap(find.byKey(const Key('chat-producer-retry')));
    await tester.pumpAndSettle();
    expect(client.llmCalls, 2);
    final retryMessages = (client.llmPayloads[1]!['messages'] as List)
        .cast<Map<String, dynamic>>();
    expect(
      retryMessages[0]['content'],
      contains('The user wants suggestions that feel like: "warm guidance"'),
    );
    expect(find.byKey(const Key('chat-producer-choice-0')), findsOneWidget);
    expect(input.text, 'my own draft');
  });

  testWidgets('dismiss clears choices and error', (tester) async {
    final client = _ProducerClient()..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'seed';
    await _tapWand(tester);
    expect(find.byKey(const Key('chat-producer-choice-0')), findsOneWidget);

    await tester.tap(find.byKey(const Key('chat-producer-dismiss')));
    await tester.pump();
    expect(find.byKey(const Key('chat-producer-panel')), findsNothing);

    // Wand again starts a fresh generation.
    input.text = 'seed two';
    await _tapWand(tester);
    expect(client.llmCalls, 2);
  });

  testWidgets('a send start clears the panel', (tester) async {
    final client = _ProducerClient()
      ..sendMode = 'enter'
      ..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'seed';
    await _tapWand(tester);
    expect(find.byKey(const Key('chat-producer-panel')), findsOneWidget);

    // Tap a choice to fill the draft, then send it.
    await tester.tap(find.byKey(const Key('chat-producer-choice-0')));
    await tester.pump();
    expect(input.text, 'tell me more');
    await _enter(tester);
    expect(client.sends, <String>['tell me more']);
    expect(find.byKey(const Key('chat-producer-panel')), findsNothing);
  });

  testWidgets('session switch clears the panel and discards late results', (
    tester,
  ) async {
    final client = _ProducerClient()..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'seed';

    final gate = Completer<RpcReply>();
    client.llmGate = gate;
    await tester.tap(find.byKey(const Key('chat-producer-button')));
    await tester.pump();
    expect(find.byKey(const Key('chat-producer-loading')), findsOneWidget);

    await tester.tap(find.byKey(const Key('chat-sessions-button')));
    await tester.pump();
    await tester.ensureVisible(find.widgetWithText(ListTile, 'Second session'));
    await tester.pump();
    await tester.tap(find.widgetWithText(ListTile, 'Second session'));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('chat-producer-panel')), findsNothing);

    gate.complete(
      const RpcReply(
        action: 'llm.complete',
        ok: true,
        data: <String, dynamic>{
          'text': '{}',
          'json': <String, dynamic>{
            'options': <Object?>[
              <String, dynamic>{'title': 'A', 'message': 'stale'},
            ],
          },
          'providerId': 'p',
          'model': 'm',
        },
      ),
    );
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('chat-producer-panel')), findsNothing);
  });

  testWidgets('wand is disabled while sending', (tester) async {
    final client = _ProducerClient()..suggestMode = 'disabled';
    addTearDown(client.dispose);
    final input = await _pump(tester, client, initialSessionId: 's1');
    input.text = 'seed';

    // Hold the chat.send ack so the composer stays composing.
    final sendGate = Completer<RpcReply>();
    client.sendGate = sendGate;
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pump();
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-producer-button')))
          .onPressed,
      isNull,
    );

    sendGate.complete(
      const RpcReply(
        action: 'chat.send',
        ok: true,
        data: <String, dynamic>{'sessionId': 's1', 'messageId': 'm-1'},
      ),
    );
    await tester.pumpAndSettle();
  });
}
