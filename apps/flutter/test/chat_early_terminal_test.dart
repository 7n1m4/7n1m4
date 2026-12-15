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

/// A `token.delta` carrying explicit bus stamps, which the shared fake omits.
GatewayEventFrame sequencedToken({
  String messageId = 'm-1',
  required String delta,
  int? seq,
  int? index,
  bool isFinal = false,
  String? reason,
}) {
  final frame = tokenDelta(
    messageId: messageId,
    delta: delta,
    isFinal: isFinal,
    reason: reason,
  );
  if (seq != null) frame.data['seq'] = seq;
  if (index != null) frame.data['index'] = index;
  return frame;
}

/// Buffer [frames] before the ack binds, then return the replayed deltas.
Future<List<String>> replayedDeltas(List<Map<String, dynamic>> frames) async {
  final client = _EarlyTerminalClient();
  addTearDown(client.dispose);
  client.emitStatus(DaemonConnectionState.connected);
  final ack = Completer<RpcReply>();
  client.heldSends.add(ack);
  final replayed = <Map<String, dynamic>>[];
  final composer = ChatComposerController(client: client, sessionId: 's1');
  addTearDown(composer.dispose);
  composer.onEarlyFrame = (frame) => replayed.add(frame);

  composer.input.text = 'B';
  final sending = composer.handleSend();
  for (var i = 0; i < 20 && client.sentPayloads.isEmpty; i++) {
    await Future<void>.delayed(Duration.zero);
  }
  for (final data in frames) {
    composer.bufferEarlyFrame('m-1', data);
  }
  ack.complete(_ack('m-1'));
  await sending;
  return replayed.map((frame) => frame['delta'] as String).toList();
}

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
    'stale A terminal replayed mid-B leaves the partial B turn active',
    (tester) async {
      final client = await _pump(tester);
      // Held sends bind explicitly: A to m-1, B to m-2.
      final ackA = Completer<RpcReply>();
      final ackB = Completer<RpcReply>();
      client.heldSends
        ..add(ackA)
        ..add(ackB);
      // Turn A streams in part, then completes.
      await tester.enterText(find.byType(TextField), 'A');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      ackA.complete(_ack('m-1'));
      await tester.pumpAndSettle();
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-1', delta: 'A-part'),
      );
      await tester.pump();
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-1',
          delta: 'A-end',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);

      // Turn B starts and streams partially (no terminal yet).
      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(client.sentPayloads, hasLength(2));
      ackB.complete(_ack('m-2'));
      await tester.pumpAndSettle();
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-2', delta: 'B-part'),
      );
      await tester.pump();
      expect(find.textContaining('B-part'), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // A's terminal is replayed late while B is part-streamed.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-1',
          delta: 'A-end',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pump();
      expect(
        find.widgetWithIcon(IconButton, Icons.stop),
        findsOneWidget,
        reason: 'stale A terminal finished the partial B turn',
      );
      expect(find.widgetWithIcon(IconButton, Icons.send), findsNothing);
      expect(find.textContaining('B-part'), findsOneWidget);

      // B stays active until its own terminal arrives.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-2',
          delta: 'B-end',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pumpAndSettle();
      expect(find.textContaining('B-partB-end'), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
    },
  );

  testWidgets(
    'unfinalized old terminal after replacement turn starts cannot close it',
    (tester) async {
      final client = await _pump(tester);
      final ack1 = Completer<RpcReply>();
      final ack2 = Completer<RpcReply>();
      client.heldSends
        ..add(ack1)
        ..add(ack2);

      // Turn1 is cancelled before its ack binds or any terminal applies, so
      // m-1 is never finalized; only the replacement binding can gate it.
      await tester.enterText(find.byType(TextField), 'A');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithIcon(IconButton, Icons.stop));
      await tester.pumpAndSettle();
      expect(client.cancelledSessions, contains('s1'));
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);

      // Replacement turn2 binds m-2 and streams partially.
      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      ack2.complete(_ack('m-2'));
      await tester.pumpAndSettle();
      client.emitEvent(
        tokenDelta(sessionId: 's1', messageId: 'm-2', delta: 'B-part'),
      );
      await tester.pump();
      expect(find.textContaining('B-part'), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      // Turn1's real terminal arrives only now, after replacement started.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-1',
          delta: 'stale-A-end',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pump();
      expect(
        find.widgetWithIcon(IconButton, Icons.stop),
        findsOneWidget,
        reason: 'unfinalized old terminal closed the replacement turn',
      );
      expect(find.textContaining('B-part'), findsOneWidget);
      expect(find.textContaining('stale-A-end'), findsNothing);

      // Turn2 finishes on its own terminal with only its own text.
      client.emitEvent(
        tokenDelta(
          sessionId: 's1',
          messageId: 'm-2',
          delta: 'B-end',
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pumpAndSettle();
      expect(find.textContaining('B-partB-end'), findsOneWidget);
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);

      // Resolve the superseded turn1 ack last: its serial gate must not
      // rebind m-1 or revive Stop, and the held future must not dangle.
      ack1.complete(_ack('m-1'));
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
      expect(find.textContaining('stale-A-end'), findsNothing);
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

  test(
    'buffered replay orders and dedups out-of-order pre-ack deltas',
    () async {
      final client = _EarlyTerminalClient();
      addTearDown(client.dispose);
      client.emitStatus(DaemonConnectionState.connected);
      final ack = Completer<RpcReply>();
      client.heldSends.add(ack);
      final replayed = <Map<String, dynamic>>[];
      final composer = ChatComposerController(client: client, sessionId: 's1');
      addTearDown(composer.dispose);
      composer.onEarlyFrame = (frame) => replayed.add(frame);

      composer.input.text = 'B';
      final sending = composer.handleSend();
      for (var i = 0; i < 20 && client.sentPayloads.isEmpty; i++) {
        await Future<void>.delayed(Duration.zero);
      }
      expect(client.sentPayloads, hasLength(1));
      expect(composer.isComposing, isTrue);

      Map<String, dynamic> stamped(String mid, String delta, int seq) {
        final data = tokenDelta(messageId: mid, delta: delta).data;
        // The shared fake omits the bus `seq`; inject it at the call site so
        // support/fakes.dart stays untouched. `index` is deliberately absent:
        // seq is the primary monotonic stamp, and this assertion must isolate
        // it from the secondary per-turn index guard.
        data['seq'] = seq;
        return data;
      }

      // Arrival order is 2,1,2 (out-of-order plus a replay); the daemon's
      // token stream is seq 1="A" then seq 2="B". The replay is refused at
      // arrival so it cannot consume a bounded slot.
      final first = stamped('m-1', 'B', 2);
      final second = stamped('m-1', 'A', 1);
      final replay = stamped('m-1', 'B', 2);
      expect(composer.bufferEarlyFrame('m-1', first), isTrue);
      expect(composer.bufferEarlyFrame('m-1', second), isTrue);
      expect(composer.bufferEarlyFrame('m-1', replay), isFalse);

      ack.complete(_ack('m-1'));
      await sending;

      expect(
        replayed.map((frame) => frame['delta'] as String).toList(),
        <String>['A', 'B'],
        reason: 'the out-of-order pre-ack burst was not ordered and deduped',
      );
    },
  );

  test('buffered replay orders index-stamped out-of-order deltas', () async {
    final replayed = await replayedDeltas([
      sequencedToken(delta: 'B', index: 2).data,
      sequencedToken(delta: 'A', index: 1).data,
      sequencedToken(delta: 'B', index: 2).data,
    ]);
    expect(replayed, <String>['A', 'B']);
  });

  test('buffered replay dedups a duplicate-first burst', () async {
    final replayed = await replayedDeltas([
      sequencedToken(delta: 'B', seq: 2).data,
      sequencedToken(delta: 'B', seq: 2).data,
      sequencedToken(delta: 'A', seq: 1).data,
    ]);
    expect(replayed, <String>['A', 'B']);
  });

  test(
    'mixed stamped and unstamped deltas replay in a deterministic total order',
    () async {
      final replayed = await replayedDeltas([
        sequencedToken(delta: 't3', seq: 3).data,
        sequencedToken(delta: 'plain').data,
        sequencedToken(delta: 't5', seq: 5).data,
      ]);
      expect(replayed, <String>['t3', 't5', 'plain']);
    },
  );

  testWidgets('duplicate-heavy pre-ack burst keeps the 65th unique token', (
    tester,
  ) async {
    final client = await _pump(tester);
    final ack = Completer<RpcReply>();
    client.heldSends.add(ack);
    await tester.enterText(find.byType(TextField), 'B');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pumpAndSettle();
    expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

    // 32 unique tokens, each re-published once: 64 frames fill the cap.
    for (var i = 1; i <= 32; i++) {
      for (var repeat = 0; repeat < 2; repeat++) {
        client.emitEvent(sequencedToken(delta: 't$i', seq: i, index: i - 1));
      }
    }
    // Token 33 is frame #65: duplicate replays must not crowd it out.
    client.emitEvent(sequencedToken(delta: 't33', seq: 33, index: 32));
    await tester.pump();

    ack.complete(_ack('m-1'));
    await tester.pumpAndSettle();

    expect(
      find.textContaining('t33'),
      findsOneWidget,
      reason: 'duplicate replays consumed all 64 slots before token 33',
    );
  });

  test(
    'cap eviction frees the victim stamp so a reconnect re-publish replays',
    () async {
      final client = _EarlyTerminalClient();
      addTearDown(client.dispose);
      client.emitStatus(DaemonConnectionState.connected);
      final ack1 = Completer<RpcReply>();
      final ack2 = Completer<RpcReply>();
      client.heldSends
        ..add(ack1)
        ..add(ack2);
      final replayed = <Map<String, dynamic>>[];
      final composer = ChatComposerController(client: client, sessionId: 's1');
      addTearDown(composer.dispose);
      composer.onEarlyFrame = (frame) => replayed.add(frame);

      composer.input.text = 'B';
      final sending1 = composer.handleSend();
      for (var i = 0; i < 20 && client.sentPayloads.isEmpty; i++) {
        await Future<void>.delayed(Duration.zero);
      }
      expect(client.sentPayloads, hasLength(1));

      // Fill the 64-slot delta cap with one turn's stamped deltas.
      for (var i = 1; i <= 64; i++) {
        expect(
          composer.bufferEarlyFrame(
            'A',
            sequencedToken(delta: 'a$i', seq: i, index: i).data,
          ),
          isTrue,
        );
      }
      // A newcomer from another mid evicts A seq1/index1 at the cap.
      expect(
        composer.bufferEarlyFrame(
          'B',
          sequencedToken(delta: 'b1', seq: 1, index: 1).data,
        ),
        isTrue,
      );
      // The evicted stamp is free again: a reconnect re-publish of A seq1
      // must be accepted, not refused as a still-buffered duplicate.
      expect(
        composer.bufferEarlyFrame(
          'A',
          sequencedToken(delta: 'a1-replay', seq: 1, index: 1).data,
        ),
        isTrue,
      );
      // A stamp belonging to a still-buffered frame stays deduped.
      expect(
        composer.bufferEarlyFrame(
          'A',
          sequencedToken(delta: 'a2-dup', seq: 2, index: 2).data,
        ),
        isFalse,
      );

      ack1.complete(_ack('A'));
      await sending1;
      expect(
        replayed.map((frame) => frame['delta'] as String).toList(),
        <String>['a1-replay', for (var i = 2; i <= 64; i++) 'a$i'],
        reason: 'evicted stamp blocked the reconnect re-publish',
      );

      composer.finishTurn(turnId: 'A');
      composer.input.text = 'B';
      final sending2 = composer.handleSend();
      for (var i = 0; i < 20 && client.sentPayloads.length < 2; i++) {
        await Future<void>.delayed(Duration.zero);
      }
      expect(client.sentPayloads, hasLength(2));
      // A fresh turn may reuse a stamp owned by the finished turn.
      expect(
        composer.bufferEarlyFrame(
          'A',
          sequencedToken(delta: 'a64-reuse', seq: 64, index: 64).data,
        ),
        isTrue,
      );
      ack2.complete(_ack('A'));
      await sending2;
    },
  );

  test('cap eviction frees a seq-only victim stamp, not its still-buffered sibling', () async {
    final client = _EarlyTerminalClient();
    addTearDown(client.dispose);
    client.emitStatus(DaemonConnectionState.connected);
    final ack = Completer<RpcReply>();
    client.heldSends.add(ack);
    final replayed = <Map<String, dynamic>>[];
    final composer = ChatComposerController(client: client, sessionId: 's1');
    addTearDown(composer.dispose);
    composer.onEarlyFrame = (frame) => replayed.add(frame);

    composer.input.text = 'B';
    final sending = composer.handleSend();
    for (var i = 0; i < 20 && client.sentPayloads.isEmpty; i++) {
      await Future<void>.delayed(Duration.zero);
    }
    expect(client.sentPayloads, hasLength(1));

    // A carries `seq` only. Its stamp key is "$seq/null": freeing that key
    // at the cap must not require a non-null `index`.
    for (var i = 1; i <= 64; i++) {
      expect(
        composer.bufferEarlyFrame(
          'A',
          sequencedToken(delta: 'a$i', seq: i).data,
        ),
        isTrue,
      );
    }
    // A newcomer with a DISTINCT seq evicts A's seq=1 frame at the cap. The
    // arriving key "99/null" differs from the evicted key "1/null", so a
    // mutant freeing the arriving key cannot pass this test.
    expect(
      composer.bufferEarlyFrame('B', sequencedToken(delta: 'b1', seq: 99).data),
      isTrue,
    );
    // The evicted seq-only key is free: a reconnect re-publish is accepted.
    expect(
      composer.bufferEarlyFrame(
        'A',
        sequencedToken(delta: 'a1-replay', seq: 1).data,
      ),
      isTrue,
    );
    // A seq=2 is still buffered: its key must stay deduped.
    expect(
      composer.bufferEarlyFrame(
        'A',
        sequencedToken(delta: 'a2-dup', seq: 2).data,
      ),
      isFalse,
    );

    ack.complete(_ack('A'));
    await sending;
    expect(replayed.map((frame) => frame['delta'] as String).toList(), <String>[
      'a1-replay',
      for (var i = 2; i <= 64; i++) 'a$i',
    ], reason: 'evicted seq-only stamp blocked the reconnect re-publish');
  });

  test('cap eviction frees an index-only victim stamp, not its still-buffered sibling', () async {
    final client = _EarlyTerminalClient();
    addTearDown(client.dispose);
    client.emitStatus(DaemonConnectionState.connected);
    final ack = Completer<RpcReply>();
    client.heldSends.add(ack);
    final replayed = <Map<String, dynamic>>[];
    final composer = ChatComposerController(client: client, sessionId: 's1');
    addTearDown(composer.dispose);
    composer.onEarlyFrame = (frame) => replayed.add(frame);

    composer.input.text = 'B';
    final sending = composer.handleSend();
    for (var i = 0; i < 20 && client.sentPayloads.isEmpty; i++) {
      await Future<void>.delayed(Duration.zero);
    }
    expect(client.sentPayloads, hasLength(1));

    // Mirror of the seq-only case: `index` only, so the stamp key is
    // "null/$index". A non-null `seq` must not be required to free it.
    for (var i = 1; i <= 64; i++) {
      expect(
        composer.bufferEarlyFrame(
          'A',
          sequencedToken(delta: 'a$i', index: i).data,
        ),
        isTrue,
      );
    }
    // Distinct arriving index: "null/99" vs the victim's "null/1".
    expect(
      composer.bufferEarlyFrame(
        'B',
        sequencedToken(delta: 'b1', index: 99).data,
      ),
      isTrue,
    );
    // The evicted index-only key is free: a reconnect re-publish is accepted.
    expect(
      composer.bufferEarlyFrame(
        'A',
        sequencedToken(delta: 'a1-replay', index: 1).data,
      ),
      isTrue,
    );
    // A index=2 is still buffered: its key must stay deduped.
    expect(
      composer.bufferEarlyFrame(
        'A',
        sequencedToken(delta: 'a2-dup', index: 2).data,
      ),
      isFalse,
    );

    ack.complete(_ack('A'));
    await sending;
    expect(replayed.map((frame) => frame['delta'] as String).toList(), <String>[
      'a1-replay',
      for (var i = 2; i <= 64; i++) 'a$i',
    ], reason: 'evicted index-only stamp blocked the reconnect re-publish');
  });

  test(
    'cap eviction of an unstamped victim leaves unstamped duplicates ungated',
    () async {
      final client = _EarlyTerminalClient();
      addTearDown(client.dispose);
      client.emitStatus(DaemonConnectionState.connected);
      final ack = Completer<RpcReply>();
      client.heldSends.add(ack);
      final replayed = <Map<String, dynamic>>[];
      final composer = ChatComposerController(client: client, sessionId: 's1');
      addTearDown(composer.dispose);
      composer.onEarlyFrame = (frame) => replayed.add(frame);

      composer.input.text = 'B';
      final sending = composer.handleSend();
      for (var i = 0; i < 20 && client.sentPayloads.isEmpty; i++) {
        await Future<void>.delayed(Duration.zero);
      }
      expect(client.sentPayloads, hasLength(1));

      // Frame #1 is unstamped (older daemon / shared fake) and is the victim
      // the newcomer will evict; the other 63 A frames carry full stamps.
      expect(
        composer.bufferEarlyFrame('A', tokenDelta(delta: 'plain').data),
        isTrue,
      );
      for (var i = 1; i <= 63; i++) {
        expect(
          composer.bufferEarlyFrame(
            'A',
            sequencedToken(delta: 'a$i', seq: i, index: i).data,
          ),
          isTrue,
        );
      }
      // The newcomer carries a stamp distinct from the unstamped victim's
      // (null/null vs 99/99): freeing the arriving key must not free the
      // evicted one.
      expect(
        composer.bufferEarlyFrame(
          'B',
          sequencedToken(delta: 'b-stamped', seq: 99, index: 99).data,
        ),
        isTrue,
      );
      // Two unstamped frames from the same mid must both be accepted even at
      // the cap. Evicting A's stamped a1 frees A's "1/1" key; a mutant that
      // frees the arriving "null/null" key instead leaves it deduped below.
      expect(
        composer.bufferEarlyFrame('B', tokenDelta(delta: 'b').data),
        isTrue,
      );
      expect(
        composer.bufferEarlyFrame('B', tokenDelta(delta: 'b-dup').data),
        isTrue,
      );
      // The freed a1 stamp is reusable: a reconnect re-publish is accepted,
      // while a still-buffered stamped sibling keeps its dedup key.
      expect(
        composer.bufferEarlyFrame(
          'A',
          sequencedToken(delta: 'a1-replay', seq: 1, index: 1).data,
        ),
        isTrue,
      );
      expect(
        composer.bufferEarlyFrame(
          'A',
          sequencedToken(delta: 'a3-dup', seq: 3, index: 3).data,
        ),
        isFalse,
      );

      ack.complete(_ack('B'));
      await sending;
      // Both unstamped B frames were consumed AND enqueued: a `true` return
      // that drops either one at the cap or at flush must be visible here.
      // Stamped A frames belong to another mid and are never replayed.
      expect(
        replayed.map((frame) => frame['delta'] as String).toList(),
        <String>['b', 'b-dup'],
        reason: 'unstamped frames were dropped after being consumed',
      );
    },
  );

  test(
    'cap eviction frees only the victim mid key, not a same-stamp other mid',
    () async {
      final client = _EarlyTerminalClient();
      addTearDown(client.dispose);
      client.emitStatus(DaemonConnectionState.connected);
      final ack = Completer<RpcReply>();
      client.heldSends.add(ack);
      final composer = ChatComposerController(client: client, sessionId: 's1');
      addTearDown(composer.dispose);

      composer.input.text = 'B';
      final sending = composer.handleSend();
      for (var i = 0; i < 20 && client.sentPayloads.isEmpty; i++) {
        await Future<void>.delayed(Duration.zero);
      }
      expect(client.sentPayloads, hasLength(1));

      // A and C independently carry the identical wire stamp; dedup keys are
      // per-mid, so evicting A's frame must not free C's matching key.
      for (var i = 1; i <= 63; i++) {
        expect(
          composer.bufferEarlyFrame(
            'A',
            sequencedToken(delta: 'a$i', seq: i, index: i).data,
          ),
          isTrue,
        );
      }
      expect(
        composer.bufferEarlyFrame(
          'C',
          sequencedToken(delta: 'c1', seq: 1, index: 1).data,
        ),
        isTrue,
      );
      // Frame #65 from C evicts A's seq1/index1 at the global cap.
      expect(
        composer.bufferEarlyFrame(
          'C',
          sequencedToken(delta: 'c64', seq: 64, index: 64).data,
        ),
        isTrue,
      );
      // C's own frame is still buffered: its key must survive the eviction.
      expect(
        composer.bufferEarlyFrame(
          'C',
          sequencedToken(delta: 'c1-dup', seq: 1, index: 1).data,
        ),
        isFalse,
      );
      ack.complete(_ack('C'));
      await sending;
    },
  );

  testWidgets('replayed terminal with a stale seq still releases Stop', (
    tester,
  ) async {
    final client = await _pump(tester);
    final ack = Completer<RpcReply>();
    client.heldSends.add(ack);
    await tester.enterText(find.byType(TextField), 'B');
    await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
    await tester.pumpAndSettle();

    client.emitEvent(sequencedToken(delta: 'A', seq: 10, index: 0));
    client.emitEvent(sequencedToken(delta: 'B', seq: 11, index: 1));
    // The turn's only final carries a lower seq than the last delta.
    client.emitEvent(
      sequencedToken(
        delta: '',
        seq: 10,
        index: 2,
        isFinal: true,
        reason: 'complete',
      ),
    );
    await tester.pump();

    ack.complete(_ack('m-1'));
    await tester.pumpAndSettle();

    expect(find.textContaining('AB'), findsOneWidget);
    expect(
      find.widgetWithIcon(IconButton, Icons.send),
      findsOneWidget,
      reason: 'the replayed terminal was seq-deduped away; Stop latched',
    );
    expect(find.widgetWithIcon(IconButton, Icons.stop), findsNothing);
  });

  testWidgets(
    'a stale live terminal with a lower seq cannot finalize an active turn',
    (tester) async {
      final client = await _pump(tester);
      await tester.enterText(find.byType(TextField), 'B');
      await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.stop), findsOneWidget);

      client.emitEvent(sequencedToken(delta: 'A', seq: 10, index: 0));
      await tester.pump();
      client.emitEvent(
        sequencedToken(
          delta: '',
          seq: 9,
          index: 1,
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pump();
      expect(
        find.widgetWithIcon(IconButton, Icons.stop),
        findsOneWidget,
        reason: 'a stale live terminal finalized the turn early',
      );

      client.emitEvent(
        sequencedToken(
          delta: '',
          seq: 11,
          index: 0,
          isFinal: true,
          reason: 'complete',
        ),
      );
      await tester.pumpAndSettle();
      expect(find.widgetWithIcon(IconButton, Icons.send), findsOneWidget);
    },
  );
}
