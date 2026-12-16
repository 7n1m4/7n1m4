// SPDX-License-Identifier: MIT

// Deterministic integration tests for Flutter chat transcript reconnect
// reconciliation and `token.delta` deduplication, wired to
// [MockDaemonServer] through a real [DaemonClient]. No socket, no daemon.
//
// Timing contract (mirrors int_033/int_035):
// - [createConnectedMockClient] runs inside [WidgetTester.runAsync] so the
//   auth handshake, per-call RPC timeout timers and the reconnect backoff
//   timer run on the real clock, exactly as in production.
// - [MockDaemonServer] delivers frames via scheduleMicrotask on the real
//   clock, so every frame is delivered and applied inside a runAsync pump
//   step before the test inspects the tree.
// - Reconnect waits for a real `connected` status on [DaemonClient.statusStream]
//   (real clock); the subsequent transcript rebuild is then drained with
//   fake-async pumps.
// - Teardown unmounts the tree first, then disposes the client, so no stream
//   sink is closed while a frame is being added and no timer is left pending.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_screen.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/theme/app_theme.dart';

import '../support/mock_daemon_server.dart';

/// Fast, fully deterministic backoff: one jitter-free 20 ms attempt delay.
const ReconnectPolicy _testPolicy = ReconnectPolicy(
  initialDelay: Duration(milliseconds: 20),
  maxAttempts: 5,
  jitterRatio: 0,
);

/// Assistant bubbles rendered by [ChatScreen]. Every transcript row is a
/// `Card` with a `Padding` child; user and assistant rows are told apart by
/// the bubble surface color (assistant neutral = [AppTheme.surface], user =
/// translucent [AppTheme.subtle]).
final Finder _assistantBubbles = find.byWidgetPredicate(
  (widget) =>
      widget is Card &&
      widget.child is Padding &&
      widget.color == AppTheme.surface,
);

/// Connects a mock daemon client inside a real-clock async zone, mounts the
/// [ChatScreen] and drains every connect-time RPC (context load, history,
/// persona/card reads, topic subscriptions) so no timer is left pending.
Future<({DaemonClient client, MockDaemonServer server})> _connectScreen(
  WidgetTester tester, {
  String? initialSessionId,
}) async {
  final connected = await tester.runAsync(
    () => createConnectedMockClient(
      rpcTimeout: const Duration(milliseconds: 200),
      heartbeatInterval: const Duration(minutes: 10),
      reconnectPolicy: _testPolicy,
    ),
  );
  final pair = connected!;
  final DaemonClient client = pair.client;
  final MockDaemonServer server = pair.server;

  await tester.pumpWidget(
    MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(body: ChatScreen(client: client, initialSessionId: initialSessionId)),
    ),
  );
  await _drain(tester);
  expect(
    server.subscribedTopics,
    contains(EventTopic.tokenDelta.wireName),
  );
  // Unmount before disposing so no listener/sink is touched after teardown.
  addTearDown(() async {
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pump();
    client.dispose();
  });
  return pair;
}

/// Delivers and applies every frame the mock has queued. The mock schedules
/// microtask deliveries on the real clock; each step runs a real-clock delay
/// (draining microtasks and timers) followed by a fake-async pump (running
/// the resulting setState rebuilds).
Future<void> _drain(WidgetTester tester, {int steps = 12}) async {
  for (var i = 0; i < steps; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 5)),
    );
    await tester.pump(const Duration(milliseconds: 20));
  }
}

/// Enters [text], taps Send, and drains the ack + streamed reply deltas.
Future<void> _sendTurn(WidgetTester tester, String text) async {
  await tester.enterText(find.byType(TextField), text);
  await _drain(tester, steps: 2);
  await tester.tap(find.widgetWithIcon(IconButton, Icons.send));
  await _drain(tester);
}

/// Force an unexpected transport drop on the real clock, then wait for the
/// client to regain a connected state through the bounded reconnect policy.
/// The reconnect timer and the post-reconnect resubscribe/health RPCs run on
/// the real clock, so the wait itself is a real-clock poll.
Future<void> _disconnectAndReconnect(
  WidgetTester tester,
  MockDaemonServer server,
  DaemonClient client,
) async {
  await tester.runAsync(() async {
    server.simulateDisconnect();
    await client.statusStream
        .firstWhere((s) => s.state == DaemonConnectionState.connected)
        .timeout(const Duration(seconds: 5));
    // Let the post-auth resubscription and health probe settle.
    await Future<void>.delayed(const Duration(milliseconds: 50));
  });
  expect(client.snapshot.state, DaemonConnectionState.connected);
  expect(
    server.subscribedTopics,
    contains(EventTopic.tokenDelta.wireName),
  );
  // Rebuild the widget tree after the status-driven reconciliation.
  await _drain(tester);
}

void main() {
  group('ChatScreen reconnect reconciliation + token.delta dedup', () {
    testWidgets(
      'duplicate token.delta frame (same mid + seq) is applied once',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectScreen(tester);

        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-1',
            'delta': 'Hello ',
            'seq': 1,
            'index': 0,
            'final': false,
          },
        );
        await _drain(tester);
        expect(find.textContaining('Hello'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));

        // Replayed byte-for-byte: the monotonic seq gate drops it.
        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-1',
            'delta': 'Hello ',
            'seq': 1,
            'index': 0,
            'final': false,
          },
        );
        await _drain(tester);
        expect(find.textContaining('Hello'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));
      },
    );

    testWidgets(
      'replayed frames for a finalized mid are dropped by the finalized-id gate',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectScreen(tester);

        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-1',
            'delta': 'Hi',
            'seq': 1,
            'index': 0,
            'final': false,
          },
        );
        await _drain(tester);
        expect(find.textContaining('Hi'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));

        // Terminal frame closes the turn and finalizes mid m-1.
        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-1',
            'delta': '',
            'seq': 2,
            'index': 1,
            'final': true,
            'reason': 'complete',
          },
        );
        await _drain(tester);
        expect(find.textContaining('Hi'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));

        // A replayed delta for the finalized mid must not reopen a bubble or
        // duplicate text: the finalized-id gate drops it before the seq gate.
        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-1',
            'delta': 'Hi again',
            'seq': 9,
            'index': 5,
            'final': false,
          },
        );
        await _drain(tester);
        expect(find.textContaining('Hi again'), findsNothing);
        expect(find.textContaining('Hi'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));

        // A replayed terminal for the finalized mid is equally inert.
        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-1',
            'delta': '',
            'seq': 10,
            'index': 6,
            'final': true,
            'reason': 'complete',
          },
        );
        await _drain(tester);
        expect(find.textContaining('Hi'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));
      },
    );

    testWidgets(
      'reconnect with no in-flight turn is a no-op and the stream stays live',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectScreen(
          tester,
          initialSessionId: 's1',
        );
        expect(_assistantBubbles, findsNWidgets(0));

        await _disconnectAndReconnect(tester, server, client);

        expect(_assistantBubbles, findsNWidgets(0));
        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-1',
            'delta': 'after reconnect',
            'seq': 1,
            'index': 0,
            'final': false,
          },
        );
        await _drain(tester);
        expect(find.textContaining('after reconnect'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));
      },
    );

    testWidgets(
      'new message_id token.delta after reconnect opens a fresh assistant bubble',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectScreen(
          tester,
          initialSessionId: 's1',
        );

        await _sendTurn(tester, 'first turn');
        expect(
          find.textContaining('Hello from mock daemon'),
          findsOneWidget,
        );
        expect(_assistantBubbles, findsNWidgets(1));

        await _disconnectAndReconnect(tester, server, client);

        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-new',
            'delta': 'brand new reply',
            'seq': 5,
            'index': 0,
            'final': false,
          },
        );
        await _drain(tester);
        expect(find.textContaining('brand new reply'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(2));
      },
    );

    testWidgets(
      'reconnect after a completed turn keeps the transcript consistent',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectScreen(
          tester,
          initialSessionId: 's1',
        );

        await _sendTurn(tester, 'completed turn');
        expect(
          find.textContaining('Hello from mock daemon'),
          findsOneWidget,
        );
        final before = _assistantBubbles.evaluate().length;
        expect(before, 1);

        await _disconnectAndReconnect(tester, server, client);

        // Reconciliation early-returns (turn already finalized), so the
        // transcript is byte-identical across the reconnect.
        expect(_assistantBubbles.evaluate().length, before);
        expect(find.textContaining('Hello from mock daemon'), findsOneWidget);
      },
    );

    testWidgets(
      'stale delta with no user turn to match leaves the transcript untouched',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectScreen(
          tester,
          initialSessionId: 's1',
        );

        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-1',
            'delta': 'partial ',
            'seq': 1,
            'index': 0,
            'final': false,
          },
        );
        await _drain(tester);
        expect(find.textContaining('partial'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));

        // Reconciliation finds no user turn text to pair against, so the
        // partial bubble is left exactly as streamed.
        await _disconnectAndReconnect(tester, server, client);

        expect(find.textContaining('partial'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));
      },
    );

    testWidgets(
      'replayed token.delta with stale per-turn index after reconnect is deduped',
      (WidgetTester tester) async {
        final (:client, :server) = await _connectScreen(
          tester,
          initialSessionId: 's1',
        );

        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-1',
            'delta': 'stream ',
            'seq': 9,
            'index': 0,
            'final': false,
          },
        );
        await _drain(tester);
        expect(find.textContaining('stream'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));

        await _disconnectAndReconnect(tester, server, client);

        // Same mid, same seq: the monotonic per-turn gate drops the replay.
        server.emitEvent(
          EventTopic.tokenDelta.wireName,
          <String, dynamic>{
            'session_id': 's1',
            'message_id': 'm-1',
            'delta': 'stream ',
            'seq': 9,
            'index': 0,
            'final': false,
          },
        );
        await _drain(tester);
        expect(find.textContaining('stream'), findsOneWidget);
        expect(_assistantBubbles, findsNWidgets(1));
      },
    );
  });
}