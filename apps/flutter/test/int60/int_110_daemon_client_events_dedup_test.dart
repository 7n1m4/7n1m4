// SPDX-License-Identifier: MIT

// Deterministic integration tests for [DaemonClient] event handling against
// [MockDaemonServer]: subscription lifecycle, `seq` ordering, `token.delta`
// pass-through semantics (the client does not dedup; consumers such as
// ChatScreen do), and `presence.changed`/`status.changed` replay-drop through
// [PresenceEventStateBinding]. Every frame crosses the real
// [GatewayEventFrame] codec and is delivered through the mock transport's
// in-memory socket, so no live daemon or native GPU is needed.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/presence_event_state.dart';

import '../support/mock_daemon_server.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

/// Connect a client over MockDaemonServer and await the post-auth
/// `event.subscribe` burst so pinned topics are subscribed before events fire.
Future<({DaemonClient client, MockDaemonServer server})> _connectedClient() async {
  final env = await createConnectedMockClient();
  await _pump();
  await _pump();
  return env;
}

void main() {
  group('DaemonClient events dedup (@MockDaemonServer)', () {
    // --- Event subscription & seq ordering ---------------------------------

    test('onEvent receives frames in bus seq order and matches subscribed topics',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      // Pinned built-in topics are subscribed right after auth.
      expect(
        server.subscribedTopics,
        containsAll(<String>[
          EventTopic.tokenDelta.wireName,
          EventTopic.presenceChanged.wireName,
          EventTopic.statusChanged.wireName,
        ]),
      );

      final received = <GatewayEventFrame>[];
      client.onEvent((e) => received.add(e));

      server.emitEvent('token.delta', {
        'session_id': 's1',
        'message_id': 'm-1',
        'delta': 'a',
        'seq': 1,
        'index': 0,
        'final': false,
      });
      server.emitEvent('presence.changed', {
        'subject': 'u1',
        'state': 'online',
        'seq': 2,
        'ts_ms': 1000,
      });
      server.emitEvent('status.changed', {
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
        'seq': 3,
        'ts_ms': 2000,
      });
      await _pump();
      await _pump();

      expect(received, hasLength(3));
      expect(received[0].topic, EventTopic.tokenDelta);
      expect(received[1].topic, EventTopic.presenceChanged);
      expect(received[2].topic, EventTopic.statusChanged);
      expect(received[0].data['seq'], 1);
      expect(received[1].data['seq'], 2);
      expect(received[2].data['seq'], 3);
    });

    test('event frames from an unknown topic reach onEvent untyped',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final received = <GatewayEventFrame>[];
      client.onEvent((e) => received.add(e));

      // Unknown topics pass through even though they are not pinned.
      server.emitEvent('custom.topic', {'foo': 'bar', 'seq': 9}, force: true);
      await _pump();
      await _pump();

      expect(received, hasLength(1));
      expect(received.single.topic, EventTopic.unknown);
      expect(received.single.data['foo'], 'bar');
      expect(received.single.data['seq'], 9);
    });

    // --- token.delta pass-through (no client-level dedup) ------------------

    test('token.delta frames pass through without client dedup',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      // DaemonClient is a pass-through: it delivers every frame to listeners;
      // dedup of token.delta is a consumer concern (ChatScreen._acceptTokenFrame).
      final deltas = <String>[];
      client.onEvent((e) {
        if (e.topic == EventTopic.tokenDelta) {
          deltas.add(e.data['delta'] as String);
        }
      });

      // Identical bus seq delivered twice: both pass through.
      server.emitEvent('token.delta', {
        'session_id': 's1',
        'message_id': 'm-1',
        'delta': 'He',
        'seq': 5,
        'index': 0,
        'final': false,
      });
      server.emitEvent('token.delta', {
        'session_id': 's1',
        'message_id': 'm-1',
        'delta': 'He',
        'seq': 5,
        'index': 0,
        'final': false,
      });
      await _pump();
      await _pump();

      expect(deltas, equals(<String>['He', 'He']));
    });

    test('token.delta advances per-turn with increasing seq/index',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final texts = <String>[];
      client.onEvent((e) {
        if (e.topic == EventTopic.tokenDelta) {
          texts.add(e.data['delta'] as String);
        }
      });

      server.emitEvent('token.delta', {
        'session_id': 's1',
        'message_id': 'm-1',
        'delta': 'Hel',
        'seq': 10,
        'index': 0,
        'final': false,
      });
      server.emitEvent('token.delta', {
        'session_id': 's1',
        'message_id': 'm-1',
        'delta': 'lo',
        'seq': 11,
        'index': 1,
        'final': false,
      });
      server.emitEvent('token.delta', {
        'session_id': 's1',
        'message_id': 'm-1',
        'delta': '!',
        'seq': 12,
        'index': 2,
        'final': true,
        'reason': 'complete',
      });
      await _pump();
      await _pump();

      expect(texts, equals(<String>['Hel', 'lo', '!']));
    });

    test('token.delta frames without seq/index still pass through',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final count = <int>[];
      client.onEvent((e) {
        if (e.topic == EventTopic.tokenDelta) count.add(1);
      });

      // Frames without seq/index (older daemons) bypass any downstream dedup
      // and are delivered as-is by the client.
      server.emitEvent('token.delta', {
        'session_id': 's1',
        'message_id': 'm-1',
        'delta': 'x',
        'final': false,
      });
      server.emitEvent('token.delta', {
        'session_id': 's1',
        'message_id': 'm-1',
        'delta': 'y',
        'final': false,
      });
      await _pump();
      await _pump();

      expect(count, hasLength(2));
    });

    // --- presence.changed replay-drop via PresenceEventStateBinding --------

    test('presence.changed replay-drop via binding (seq <= last dropped)',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final state = PresenceEventState();
      addTearDown(state.dispose);
      final binding = PresenceEventStateBinding(client: client, state: state);
      addTearDown(binding.dispose);

      server.emitEvent('presence.changed', {
        'subject': 'u1',
        'state': 'online',
        'seq': 8,
        'ts_ms': 1000,
      });
      server.emitEvent('presence.changed', {
        'subject': 'u1',
        'state': 'away',
        'seq': 7,
        'ts_ms': 900,
      });
      await _pump();
      await _pump();

      expect(state.snapshot.presenceOf('u1'), isNotNull);
      expect(state.snapshot.presenceOf('u1')!.state, 'online');
      expect(state.snapshot.presenceOf('u1')!.seq, 8);
    });

    test('presence.changed advances per subject with increasing seq',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final state = PresenceEventState();
      addTearDown(state.dispose);
      final binding = PresenceEventStateBinding(client: client, state: state);
      addTearDown(binding.dispose);

      server.emitEvent('presence.changed', {
        'subject': 'u1',
        'state': 'online',
        'seq': 1,
        'ts_ms': 1000,
      });
      server.emitEvent('presence.changed', {
        'subject': 'u1',
        'state': 'away',
        'seq': 2,
        'ts_ms': 2000,
      });
      server.emitEvent('presence.changed', {
        'subject': 'u2',
        'state': 'online',
        'seq': 1,
        'ts_ms': 2000,
      });
      await _pump();
      await _pump();

      expect(state.snapshot.presenceOf('u1')!.state, 'away');
      expect(state.snapshot.presenceOf('u1')!.seq, 2);
      expect(state.snapshot.presenceOf('u2')!.state, 'online');
      expect(state.snapshot.presenceOf('u2')!.seq, 1);
    });

    test('presence.changed with wrongly typed fields is skipped by binding',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final state = PresenceEventState();
      addTearDown(state.dispose);
      final binding = PresenceEventStateBinding(client: client, state: state);
      addTearDown(binding.dispose);

      server.emitEvent('presence.changed', {
        'subject': 'u1',
        'state': 'online',
        'seq': 1,
        'ts_ms': 1000,
      });
      // `seq` as a string fails PresenceChangedData.fromJson => skipped.
      server.emitEvent('presence.changed', {
        'subject': 'u1',
        'state': 'away',
        'seq': 'not-an-int',
        'ts_ms': 2000,
      });
      await _pump();
      await _pump();

      expect(state.snapshot.presenceOf('u1')!.state, 'online');
      expect(state.snapshot.presenceOf('u1')!.seq, 1);
    });

    // --- status.changed replay-drop via PresenceEventStateBinding ----------

    test('status.changed replay-drop via binding (seq <= last dropped)',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final state = PresenceEventState();
      addTearDown(state.dispose);
      final binding = PresenceEventStateBinding(client: client, state: state);
      addTearDown(binding.dispose);

      server.emitEvent('status.changed', {
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
        'seq': 50,
        'ts_ms': 1000,
      });
      server.emitEvent('status.changed', {
        'core_available': false,
        'store_available': false,
        'store_health': 'unavailable',
        'seq': 49,
        'ts_ms': 900,
      });
      await _pump();
      await _pump();

      expect(state.snapshot.coreHealth, isNotNull);
      expect(state.snapshot.coreHealth!.storeHealth, 'ok');
      expect(state.snapshot.coreHealth!.seq, 50);
    });

    test('status.changed advances with increasing seq via binding',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final state = PresenceEventState();
      addTearDown(state.dispose);
      final binding = PresenceEventStateBinding(client: client, state: state);
      addTearDown(binding.dispose);

      server.emitEvent('status.changed', {
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
        'seq': 1,
        'ts_ms': 1000,
      });
      server.emitEvent('status.changed', {
        'core_available': false,
        'store_available': false,
        'store_health': 'degraded',
        'seq': 2,
        'ts_ms': 2000,
      });
      await _pump();
      await _pump();

      expect(state.snapshot.coreHealth!.storeHealth, 'degraded');
      expect(state.snapshot.coreHealth!.seq, 2);
    });

    test('status.changed with wrongly typed fields is skipped by binding',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final state = PresenceEventState();
      addTearDown(state.dispose);
      final binding = PresenceEventStateBinding(client: client, state: state);
      addTearDown(binding.dispose);

      server.emitEvent('status.changed', {
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
        'seq': 1,
        'ts_ms': 1000,
      });
      // `core_available` as a string fails StatusChangedData.fromJson => skipped.
      server.emitEvent('status.changed', {
        'core_available': 'no',
        'store_available': false,
        'store_health': 'unavailable',
        'seq': 2,
        'ts_ms': 2000,
      });
      await _pump();
      await _pump();

      expect(state.snapshot.coreHealth!.coreAvailable, isTrue);
      expect(state.snapshot.coreHealth!.seq, 1);
    });

    // --- Subscriber lifecycle ----------------------------------------------

    test('onEvent unsubscribe handle stops further deliveries',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final count = <int>[];
      final unsub = client.onEvent((_) => count.add(1));

      server.emitEvent('token.delta', {
        'session_id': 's1',
        'message_id': 'm-1',
        'delta': 'a',
        'seq': 1,
        'index': 0,
        'final': false,
      });
      await _pump();
      await _pump();
      expect(count, hasLength(1));

      unsub();
      server.emitEvent('token.delta', {
        'session_id': 's1',
        'message_id': 'm-1',
        'delta': 'b',
        'seq': 2,
        'index': 1,
        'final': false,
      });
      await _pump();
      await _pump();

      expect(count, hasLength(1));
    });

    // --- MockDaemonServer wire contract ------------------------------------

    test('emitEvent assigns strictly increasing bus seq across events',
        () async {
      final env = await _connectedClient();
      final client = env.client;
      final server = env.server;
      addTearDown(client.dispose);

      final seqs = <int>[];
      client.onEvent((e) {
        final s = e.data['seq'];
        if (s is int) seqs.add(s);
      });
      await _pump();

      server.emitEvent('token.delta', {'session_id': 's1', 'delta': 'a'});
      server.emitEvent('presence.changed', {'subject': 'u1', 'state': 'online'});
      server.emitEvent('status.changed', {
        'core_available': true,
        'store_available': true,
        'store_health': 'ok',
      });
      await _pump();
      await _pump();

      expect(seqs.length, greaterThanOrEqualTo(3));
      for (var i = 1; i < seqs.length; i++) {
        expect(seqs[i], greaterThan(seqs[i - 1]),
            reason: 'bus seq must strictly increase per event');
      }
    });
  });
}
