// SPDX-License-Identifier: GPL-3.0-or-later

// Early-terminal retention: a terminal that beats its chat.send ack is held
// until the owning ack binds its message id. These tests observe behavior only
// through the widget and the controller's public API — no predicate helper is
// imported — so they stay valid when the predicate's implementation changes.

import 'dart:async';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_composer_controller.dart';
import 'package:anima_control/features/chat/chat_screen.dart';

import 'support/fakes.dart';

class _EarlyTerminalClient extends FakeChatClient {
  final List<Completer<RpcReply>> heldSends = <Completer<RpcReply>>[];
  final List<Map<String, dynamic>?> sentPayloads = <Map<String, dynamic>?>[];

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (action == 'chat.send') {
      sentPayloads.add(payload);
      if (heldSends.isNotEmpty) return heldSends.removeAt(0).future;
      return _ack('m-1');
    }
    if (action == 'settings.get') {
      final section = payload?['section'];
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'settings': <String, dynamic>{
            if (section == 'chat') 'sendMode': 'enter',
          },
        },
      );
    }
    if (action == 'chat.history') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'messages': <Map<String, dynamic>>[],
          'truncated': false,
        },
      );
    }
    if (action == 'sessions.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'sessions': <Map<String, dynamic>>[]},
      );
    }
    if (action == 'cards.list') {
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'cards': <Map<String, dynamic>>[]},
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  }
}

RpcReply _ack(String mid) => RpcReply(
  action: 'chat.send',
  ok: true,
  data: <String, dynamic>{'sessionId': 's1', 'messageId': mid},
);

Future<_EarlyTerminalClient> _pump(WidgetTester tester) async {
  final client = _EarlyTerminalClient();
  addTearDown(client.dispose);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: ChatScreen(client: client, initialSessionId: 's1'),
      ),
    ),
  );
  await tester.pump();
  await tester.pump();
  client.emitStatus(DaemonConnectionState.connected);
  await tester.pumpAndSettle();
  return client;
}

void main() {
  testWidgets(
    'cancel turn1 then resend turn2: a late turn1 terminal cannot latch Stop',
    (tester) async {
      final client = await _pump(tester);
      final ack1 = Completer<RpcReply>();
      final ack2 = Completer<RpcReply>();
      client.heldSends
        ..add(ack1)
        ..add(ack2);

      // Turn1 starts with no bound id: its ack is still in flight.
      await tester.enterText(find.byType(TextField), 'A');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(client.sentPayloads, hasLength(1));
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // Stop cancels turn1 before its ack can bind a turn id.
      await tester.tap(find.widgetWithIcon(IconButton, Icons.stop));
      await tester.pumpAndSettle();
      expect(client.cancelledSessions, contains('s1'));
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);

      // Turn2 is sent while both acks are still outstanding, so its terminal
      // and turn1's late terminal both arrive before any id is bound.
      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(client.sentPayloads, hasLength(2));
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // turn2's terminal is reason-only (final:false, reason:'error'): the
      // cancelled/error path is terminal on its own, not just final:true.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-2',
          delta: '',
          isFinal: false,
          reason: 'error',
        ),
      );
      await tester.pump();
      // The exact clobbering permutation: turn1's terminal arrives last.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-1',
          delta: 'stale-1',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pump();
      expect(find.text('stale-1'), findsNothing);

      ack2.complete(_ack('m-2'));
      await tester.pumpAndSettle();

      expect(find.text('stale-1'), findsNothing);
      expect(
        find.widgetWithIcon(IconButton, Icons.send),
        findsOneWidget,
        reason:
            'turn2 terminal was evicted by turn1 late terminal; Stop latched',
      );
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
    },
  );

  testWidgets(
    '64 deltas then a terminal with a non-empty delta keeps the tail text',
    (tester) async {
      final client = await _pump(tester);
      final ack = Completer<RpcReply>();
      client.heldSends.add(ack);

      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // The delta buffer caps at 64; the terminal is frame #65 and carries
      // its own tail delta, which must survive and be appended last.
      for (var i = 0; i < 64; i++) {
        client.emitEvent(
          tokenDelta(sessionId: 's1', messageId: 'm-B', delta: 'd$i'),
        );
      }
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-B',
          delta: 'TAIL',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pump();

      ack.complete(_ack('m-B'));
      await tester.pumpAndSettle();

      expect(find.textContaining('d63TAIL'), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
    },
  );

  test(
    'turn2 terminal replays after turn2 text; late turn1 terminal is filtered',
    () async {
      final client = _EarlyTerminalClient();
      addTearDown(client.dispose);
      client.emitStatus(DaemonConnectionState.connected);
      final ack2 = Completer<RpcReply>();
      client.heldSends.add(ack2);
      final replayed = <Map<String, dynamic>>[];
      final composer = ChatComposerController(client: client, sessionId: 's1');
      addTearDown(composer.dispose);
      // Mirror the screen's sink: replaying a terminal is what releases Stop.
      // The predicate is inlined here on purpose — this file never imports the
      // helper under test.
      composer.onEarlyFrame = (frame) {
        replayed.add(frame);
        final terminal =
            frame['final'] == true ||
            frame['reason'] == 'cancelled' ||
            frame['reason'] == 'error';
        if (terminal) {
          composer.finishTurn(turnId: frame['message_id'] as String? ?? '');
        }
      };
      composer.input.text = 'B';
      final sending = composer.handleSend();
      for (var i = 0; i < 20 && client.sentPayloads.isEmpty; i++) {
        await Future<void>.delayed(Duration.zero);
      }
      expect(client.sentPayloads, hasLength(1));
      expect(composer.isComposing, isTrue);

      expect(
        composer.bufferEarlyFrame(
          'm-2',
          tokenDelta(messageId: 'm-2', delta: 'd0').data,
        ),
        isTrue,
      );
      expect(
        composer.bufferEarlyFrame(
          'm-2',
          tokenDelta(
            messageId: 'm-2',
            delta: '',
            isFinal: false,
            reason: 'error',
          ).data,
        ),
        isTrue,
      );
      expect(
        composer.bufferEarlyFrame(
          'm-1',
          tokenDelta(
            messageId: 'm-1',
            delta: 'stale-1',
            isFinal: true,
            reason: 'complete',
          ).data,
        ),
        isTrue,
      );

      ack2.complete(_ack('m-2'));
      await sending;

      // A List<Map> can never contain a String: assert the frames themselves.
      expect(
        replayed.any(
          (frame) =>
              frame['message_id'] == 'm-1' ||
              (frame['data'] as Map<String, dynamic>?)?['delta'] == 'stale-1',
        ),
        isFalse,
        reason: 'stale m-1 terminal or its delta was replayed',
      );
      expect(replayed.map((frame) => frame['message_id']), <String>[
        'm-2',
        'm-2',
      ]);
      expect(replayed.first['delta'], 'd0');
      expect(replayed.last['reason'], 'error');
      expect(
        composer.isComposing,
        isFalse,
        reason: 'turn2 reason-only terminal did not release the Stop lock',
      );
    },
  );

  testWidgets(
    'terminal cap evicts the oldest mid so the ninth owning terminal survives',
    (tester) async {
      final client = await _pump(tester);
      final ack = Completer<RpcReply>();
      client.heldSends.add(ack);

      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // Eight distinct stale terminals fill the bounded terminal map while no
      // turn id is bound yet.
      for (var i = 0; i < 8; i++) {
        client.emitEvent(
          tokenDelta(
            sessionId: 's1',
            messageId: 'stale-$i',
            delta: '',
            isFinal: true,
            reason: 'complete',
          ),
        );
      }
      // The ninth is the owning turn's terminal: it must evict the oldest
      // stale mid rather than be dropped itself.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-own',
          delta: '',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pump();

      ack.complete(_ack('m-own'));
      await tester.pumpAndSettle();

      expect(
        find.widgetWithIcon(IconButton, Icons.send),
        findsOneWidget,
        reason: 'owning terminal at the cap was dropped; Stop latched',
      );
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
    },
  );

  testWidgets(
    'delta cap evicts a stale mid so the arriving turn keeps its text',
    (tester) async {
      final client = await _pump(tester);
      final ack = Completer<RpcReply>();
      client.heldSends.add(ack);

      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // A single stale mid floods the 64-slot delta buffer.
      for (var i = 0; i < 64; i++) {
        client.emitEvent(
          tokenDelta(sessionId: 's1', messageId: 'stale-mid', delta: 's$i'),
        );
      }
      // The owning turn's own delta is frame #65: it must displace the oldest
      // stale frame, not be dropped for lack of room.
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-own', delta: 'OWN'),
      );
      await tester.pump();

      ack.complete(_ack('m-own'));
      await tester.pumpAndSettle();

      expect(
        find.textContaining('OWN'),
        findsOneWidget,
        reason: 'owning delta was dropped by stale frames at the global cap',
      );
      expect(find.textContaining('s0'), findsNothing);
    },
  );
}
