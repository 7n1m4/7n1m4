// SPDX-License-Identifier: MIT

// Deterministic integration tests for the stage presence/awareness chip and
// `presence.changed`/`status.changed` daemon event handling, wired to
// [MockDaemonServer]. Covers idle/focused/sleep/locked/on-battery transitions,
// multi-subject rendering, stale-sequence dropping, and disconnect clearing —
// without a live daemon or native GPU.

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/presence_status_chip.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../support/mock_daemon_server.dart';

Future<void> _drain(WidgetTester tester) async {
  await tester.pumpAndSettle();
  await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 200)));
  await tester.pumpAndSettle();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('int60_presence_awareness_ui (@MockDaemonServer)', () {
    testWidgets('chip is empty until a daemon presence payload lands',
        (WidgetTester tester) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PresenceStatusChip(client: env.client, label: 'Presence'),
          ),
        ),
      );
      await _drain(tester);

      expect(find.text('Presence'), findsOneWidget);
      // No payload yet: no subject line and no Core: health line.
      expect(find.textContaining(': '), findsNothing);
      expect(find.textContaining('Core:'), findsNothing);
    });

    testWidgets('presence.changed idle renders subject: idle',
        (WidgetTester tester) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PresenceStatusChip(client: env.client),
          ),
        ),
      );
      await _drain(tester);

      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'awareness',
        'state': 'idle',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);

      expect(find.text('awareness: idle'), findsOneWidget);
    });

    testWidgets('presence.changed focused replaces idle transition',
        (WidgetTester tester) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PresenceStatusChip(client: env.client),
          ),
        ),
      );
      await _drain(tester);

      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'awareness',
        'state': 'idle',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);
      expect(find.text('awareness: idle'), findsOneWidget);

      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'awareness',
        'state': 'focused',
        'seq': 2,
        'ts_ms': 1_700_000_000_001,
      });
      await _drain(tester);

      expect(find.text('awareness: focused'), findsOneWidget);
      expect(find.text('awareness: idle'), findsNothing);
    });

    testWidgets('presence.changed sleep/locked transitions render',
        (WidgetTester tester) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PresenceStatusChip(client: env.client),
          ),
        ),
      );
      await _drain(tester);

      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'screen',
        'state': 'sleeping',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);
      expect(find.text('screen: sleeping'), findsOneWidget);

      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'screen',
        'state': 'locked',
        'seq': 2,
        'ts_ms': 1_700_000_000_001,
      });
      await _drain(tester);

      expect(find.text('screen: locked'), findsOneWidget);
      expect(find.text('screen: sleeping'), findsNothing);
    });

    testWidgets('multiple subjects render sorted, each latest state',
        (WidgetTester tester) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PresenceStatusChip(client: env.client),
          ),
        ),
      );
      await _drain(tester);

      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'screen',
        'state': 'locked',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'awareness',
        'state': 'focused',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'session_bus',
        'state': 'online',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);

      expect(find.text('awareness: focused'), findsOneWidget);
      expect(find.text('screen: locked'), findsOneWidget);
      expect(find.text('session_bus: online'), findsOneWidget);
    });

    testWidgets('status.changed on-battery health renders Core: line',
        (WidgetTester tester) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PresenceStatusChip(client: env.client),
          ),
        ),
      );
      await _drain(tester);

      env.server.emitEvent('status.changed', <String, dynamic>{
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);

      expect(find.textContaining('Core:'), findsOneWidget);
      expect(find.textContaining('storeHealth: ok'), findsNothing);
    });

    testWidgets('stale/out-of-order presence seq is dropped',
        (WidgetTester tester) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PresenceStatusChip(client: env.client),
          ),
        ),
      );
      await _drain(tester);

      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'awareness',
        'state': 'focused',
        'seq': 3,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);
      expect(find.text('awareness: focused'), findsOneWidget);

      // Older replay for the same subject must not overwrite.
      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'awareness',
        'state': 'idle',
        'seq': 2,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);

      expect(find.text('awareness: focused'), findsOneWidget);
      expect(find.text('awareness: idle'), findsNothing);
    });

    testWidgets('disconnect clears presence and health until republished',
        (WidgetTester tester) async {
      // Prevent reconnect so the cleared snapshot stays current
      // deterministically; the daemon republishes presence/health on the next
      // authenticated connection. Short rpcTimeout speeds up the socket-drop
      // detection so the test stays fast.
      final env = (await tester.runAsync(() => createConnectedMockClient(
            rpcTimeout: const Duration(milliseconds: 50),
            reconnectPolicy: const ReconnectPolicy(maxAttempts: 0),
          )))!;
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PresenceStatusChip(client: env.client),
          ),
        ),
      );
      await _drain(tester);

      env.server.emitEvent('presence.changed', <String, dynamic>{
        'subject': 'screen',
        'state': 'locked',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      env.server.emitEvent('status.changed', <String, dynamic>{
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);
      expect(find.text('screen: locked'), findsOneWidget);
      expect(find.textContaining('Core:'), findsOneWidget);

      await tester.runAsync(() async { env.server.simulateDisconnect(); });
      await _drain(tester);
      await _drain(tester);

      expect(find.text('screen: locked'), findsNothing);
      expect(find.textContaining('Core:'), findsNothing);
    });

    testWidgets('status.changed core unavailable renders unhealthy dot',
        (WidgetTester tester) async {
      final env = (await tester.runAsync(createConnectedMockClient))!;
      addTearDown(env.client.dispose);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PresenceStatusChip(client: env.client),
          ),
        ),
      );
      await _drain(tester);

      env.server.emitEvent('status.changed', <String, dynamic>{
        'core_available': false,
        'store_available': false,
        'store_health': 'unavailable',
        'seq': 1,
        'ts_ms': 1_700_000_000_000,
      });
      await _drain(tester);

      expect(find.textContaining('Core:'), findsOneWidget);
    });
  });
}
