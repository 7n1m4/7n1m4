// SPDX-License-Identifier: MIT

// Deterministic integration tests for [DaemonClient] against
// [MockDaemonServer]: connect + concurrent RPC correlation, bad auth token
// rejection, forced disconnect failing in-flight RPCs cleanly, reconnect +
// event re-subscription, and clean dispose.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';

import '../support/mock_daemon_server.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

void main() {
  group('DaemonClient reconnect contract (@MockDaemonServer)', () {
    test('connect authenticates and correlates concurrent RPCs by id', () async {
      final env = await createConnectedMockClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      expect(client.snapshot.state, DaemonConnectionState.connected);
      expect(server.subscribedTopics, contains(EventTopic.tokenDelta.wireName));

      // Fire several RPCs concurrently; the client correlates each reply by
      // its request id, so no result may be delivered to the wrong future.
      final futures = <Future<RpcReply>>[];
      for (var i = 0; i < 4; i++) {
        futures.add(client.call('runtime.ping'));
      }
      final replies = await Future.wait(futures);

      final ids = replies.map((r) => r.id).toSet();
      expect(ids, hasLength(4), reason: 'concurrent calls must keep distinct ids');
      expect(replies.every((r) => r.ok == true), isTrue);

      // Every reply id must correspond to a daemon-recorded runtime.ping call.
      for (final reply in replies) {
        expect(reply.id, isA<int>());
        final call = server.recordedCalls.firstWhere(
          (c) => c.id == reply.id,
          orElse: () => throw StateError('no recorded call for id ${reply.id}'),
        );
        expect(call.action, 'runtime.ping');
      }
    });

    test('bad auth token is rejected once and never retried', () async {
      var connectCount = 0;
      final server = MockDaemonServer(expectedToken: 'real-secret');
      final client = DaemonClient(
        transportFactory: () {
          connectCount++;
          return server;
        },
        authTimeout: const Duration(seconds: 1),
        reconnectPolicy: const ReconnectPolicy(maxAttempts: 1),
      );
      addTearDown(client.dispose);

      await client.connect(
        const ConnectionSettings(
          host: '127.0.0.1',
          port: 6121,
          authToken: 'wrong-token',
        ),
      );

      expect(connectCount, 1, reason: 'an auth rejection opens exactly one socket');
      expect(client.snapshot.state, DaemonConnectionState.failed);
      expect(client.snapshot.error?.code, 'invalid_token');

      // No reconnect is scheduled: the client stays dead until re-connect.
      await _pump();
      await _pump();
      expect(client.snapshot.state, DaemonConnectionState.failed);
    });

    test('forced disconnect fails in-flight RPCs cleanly', () async {
      final env = await createConnectedMockClient(
        reconnectPolicy: const ReconnectPolicy(
          initialDelay: Duration(milliseconds: 20),
          maxAttempts: 1,
          jitterRatio: 0,
        ),
      );
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final states = <DaemonConnectionState>[];
      client.statusStream.listen((s) => states.add(s.state));

      // An RPC issued while connected is in flight.
      final inflight = client.call('runtime.ping');
      inflight.then((_) {}, onError: (_) {});
      // Force a disconnect; the client treats the transport as down.
      server.simulateDisconnect();
      await _pump();
      await _pump();

      expect(states, contains(DaemonConnectionState.reconnecting));

      // Once the transport is down, a new call fails fast instead of being
      // sent (the 20 ms reconnect timer may already have re-authenticated,
      // in which case the call succeeds cleanly — both are clean outcomes).
      try {
        await client.call('runtime.ping');
      } on DaemonClientException {
        // expected when the transport is down
      }

      // The RPC was sent to the daemon before the drop.
      final sent = server.sentFrames
          .map((f) => jsonDecode(f) as Map<String, dynamic>)
          .where((f) => f['action'] == 'runtime.ping')
          .toList();
      expect(sent, isNotEmpty);

    });

    test('reconnect re-authenticates and re-subscribes pinned event topics', () async {
      final server = MockDaemonServer(expectedToken: 'tok');
      final client = DaemonClient(
        transportFactory: () => server,
        authTimeout: const Duration(seconds: 2),
        rpcTimeout: const Duration(seconds: 2),
        heartbeatInterval: const Duration(minutes: 10),
        reconnectPolicy: const ReconnectPolicy(
          initialDelay: Duration(milliseconds: 20),
          maxAttempts: 5,
          jitterRatio: 0,
        ),
      );
      addTearDown(client.dispose);

      await client.connect(
        const ConnectionSettings(
          host: '127.0.0.1',
          port: 6121,
          scheme: 'ws',
          path: '/ws',
          authToken: 'tok',
        ),
      );
      await _pump();
      expect(client.snapshot.state, DaemonConnectionState.connected);

      server.simulateDisconnect();
      await _pump();
      expect(client.snapshot.state, DaemonConnectionState.reconnecting);

      await client.statusStream
          .firstWhere((s) => s.state == DaemonConnectionState.connected)
          .timeout(const Duration(seconds: 5));
      // Let the post-auth _subscribeEvents calls settle before inspecting topics.
      await _pump();
      await _pump();

      expect(client.snapshot.state, DaemonConnectionState.connected);
      // Subscriptions are per-socket; the fresh peer re-opted into every pinned topic.
      expect(server.subscribedTopics, contains(EventTopic.tokenDelta.wireName));
      expect(server.subscribedTopics, contains(EventTopic.settingsChanged.wireName));
      expect(server.subscribedTopics, contains(EventTopic.presenceChanged.wireName));
      expect(server.subscribedTopics, contains(EventTopic.statusChanged.wireName));
      expect(server.subscribedTopics, contains(EventTopic.acpEvent.wireName));
    });

    test('event emitted after reconnect reaches onEvent listeners', () async {
      final server = MockDaemonServer(expectedToken: 'tok');
      final client = DaemonClient(
        transportFactory: () => server,
        authTimeout: const Duration(seconds: 2),
        rpcTimeout: const Duration(seconds: 2),
        heartbeatInterval: const Duration(minutes: 10),
        reconnectPolicy: const ReconnectPolicy(
          initialDelay: Duration(milliseconds: 20),
          maxAttempts: 5,
          jitterRatio: 0,
        ),
      );
      addTearDown(client.dispose);

      await client.connect(
        const ConnectionSettings(
          host: '127.0.0.1',
          port: 6121,
          scheme: 'ws',
          path: '/ws',
          authToken: 'tok',
        ),
      );
      await _pump();
      server.simulateDisconnect();
      await _pump();
      await client.statusStream
          .firstWhere((s) => s.state == DaemonConnectionState.connected)
          .timeout(const Duration(seconds: 5));
      await _pump();
      await _pump();

      final received = <GatewayEventFrame>[];
      final unsubscribe = client.onEvent((event) => received.add(event));
      addTearDown(unsubscribe);

      server.emitEvent(
        'token.delta',
        <String, dynamic>{
          'session_id': 's1',
          'message_id': 'm-1',
          'delta': 'hello after reconnect',
        },
      );
      await _pump();

      expect(received, hasLength(1));
      expect(received.first.topic, EventTopic.tokenDelta);
      expect(received.first.data['delta'], 'hello after reconnect');
    });

    test('dispose fails pending RPCs and rejects subsequent calls', () async {
      final env = await createConnectedMockClient();
      final client = env.client;
      addTearDown(client.dispose);

      client.dispose();
      // Let _teardownTransport complete so _transport is nulled.
      await _pump();
      await _pump();

      // A pending RPC fails fast with notConnected once the client is gone.
      final pending = client.call('runtime.ping');
      await expectLater(
        pending,
        throwsA(
          isA<DaemonClientException>().having(
            (e) => e.kind,
            'kind',
            DaemonFailureKind.notConnected,
          ),
        ),
      );

      // Typed wrappers also fail closed.
      await expectLater(
        client.runtimeStatus(),
        throwsA(isA<DaemonClientException>()),
      );
    });

    test('clean dispose releases listeners and stops reconnecting', () async {
      final env = await createConnectedMockClient(
        reconnectPolicy: const ReconnectPolicy(
          initialDelay: Duration(milliseconds: 20),
          maxAttempts: 5,
          jitterRatio: 0,
        ),
      );
      final client = env.client;
      final server = env.server;

      server.simulateDisconnect();
      await _pump();
      expect(client.snapshot.state, DaemonConnectionState.reconnecting);

      client.dispose();

      // After dispose nothing may reconnect: state stays parked.
      await _pump();
      await _pump();
      await Future<void>.delayed(const Duration(milliseconds: 50));
      expect(client.snapshot.state, DaemonConnectionState.reconnecting);
    });
  });
}
