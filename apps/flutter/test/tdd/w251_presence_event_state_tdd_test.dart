// SPDX-License-Identifier: MIT
// W251: targeted branches 91 (_ => false), 141 (empty-snapshot clear),
// 165 (isBound true branch) in presence_event_state.dart.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/presence_event_state.dart';

/// Captures typed hook handlers so tests can emit frames synchronously,
/// exactly as DaemonClient's event lane would deliver decoded payloads.
class _HookClient extends DaemonClient {
  _HookClient() : super(transportFactory: () => throw StateError('no transport'));

  final List<void Function(PresenceChangedData)> presenceHandlers = [];
  final List<void Function(StatusChangedData)> statusHandlers = [];

  @override
  void Function() onPresenceChanged(void Function(PresenceChangedData) listener) {
    presenceHandlers.add(listener);
    return () => presenceHandlers.remove(listener);
  }

  @override
  void Function() onStatusChanged(void Function(StatusChangedData) listener) {
    statusHandlers.add(listener);
    return () => statusHandlers.remove(listener);
  }

  void emitPresence(PresenceChangedData d) {
    for (final h in List.of(presenceHandlers)) {
      h(d);
    }
  }

  void emitStatus(StatusChangedData d) {
    for (final h in List.of(statusHandlers)) {
      h(d);
    }
  }
}

const _presence = PresenceChangedData(
  subject: 'user-42',
  state: 'online',
  seq: 7,
  tsMs: 1700000000500,
);
const _status = StatusChangedData(
  coreAvailable: true,
  storeAvailable: true,
  storeHealth: 'ok',
  seq: 100,
  tsMs: 1700000000700,
);

void main() {
  group('applyPayload default branch (line 91)', () {
    test('null and unknown payload types return false without notifying', () {
      final state = PresenceEventState();
      addTearDown(state.dispose);
      var notifications = 0;
      state.addListener(() => notifications++);

      for (final Object? payload in <Object?>[
        null,
        'online',
        42,
        3.14,
        true,
        <String, dynamic>{'subject': 'user-42', 'state': 'online'},
        <int>[1, 2],
        Object(),
      ]) {
        expect(state.applyPayload(payload), isFalse, reason: '$payload');
      }
      expect(notifications, 0);
      expect(state.snapshot.isEmpty, isTrue);
      expect(state.snapshot.presenceBySubject, isEmpty);
      expect(state.snapshot.coreHealth, isNull);
    });

    test('unknown payload after valid data leaves snapshot untouched', () {
      final state = PresenceEventState();
      addTearDown(state.dispose);
      var notifications = 0;
      state.addListener(() => notifications++);

      expect(state.applyPayload(_presence), isTrue);
      expect(notifications, 1);

      expect(state.applyPayload(null), isFalse);
      expect(state.applyPayload('away'), isFalse);
      expect(notifications, 1);
      expect(state.snapshot.presenceOf('user-42')!.state, 'online');
      expect(state.snapshot.presenceOf('user-42')!.seq, 7);
      expect(state.snapshot.presenceOf('user-42')!.tsMs, 1700000000500);
    });
  });

  group('clear() on empty snapshot (line 141)', () {
    test('clearing a fresh state is a no-op: no notify, still empty', () {
      final state = PresenceEventState();
      addTearDown(state.dispose);
      var notifications = 0;
      state.addListener(() => notifications++);

      state.clear();
      state.clear();

      expect(notifications, 0);
      expect(state.snapshot.isEmpty, isTrue);
      expect(state.snapshot.presenceOf('user-42'), isNull);
      expect(state.snapshot.coreHealth, isNull);
    });

    test('clearing after data notifies once, and a second clear is a no-op', () {
      final state = PresenceEventState();
      addTearDown(state.dispose);
      var notifications = 0;
      state.addListener(() => notifications++);

      expect(state.applyPayload(_presence), isTrue);
      expect(state.applyPayload(_status), isTrue);
      expect(notifications, 2);
      expect(state.snapshot.isEmpty, isFalse);

      state.clear();
      expect(notifications, 3);
      expect(state.snapshot.isEmpty, isTrue);
      expect(state.snapshot.presenceOf('user-42'), isNull);
      expect(state.snapshot.coreHealth, isNull);

      state.clear();
      expect(notifications, 3);

      // Seq watermarks reset: a replay of the same seq is accepted again.
      expect(state.applyPayload(_presence), isTrue);
      expect(state.snapshot.presenceOf('user-42')!.state, 'online');
      expect(state.applyPayload(_status), isTrue);
      expect(state.snapshot.coreHealth!.storeHealth, 'ok');
    });
  });

  group('PresenceEventStateBinding.isBound (line 165)', () {
    test('isBound is true after construction and false after dispose', () {
      final client = _HookClient();
      addTearDown(client.dispose);
      final state = PresenceEventState();
      addTearDown(state.dispose);

      final binding = PresenceEventStateBinding(client: client, state: state);
      addTearDown(binding.dispose);

      // True branch: both unsubscribe callbacks are stored.
      expect(binding.isBound, isTrue);
      expect(client.presenceHandlers, hasLength(1));
      expect(client.statusHandlers, hasLength(1));

      binding.dispose();
      // False branch: both callbacks cleared.
      expect(binding.isBound, isFalse);
      expect(client.presenceHandlers, isEmpty);
      expect(client.statusHandlers, isEmpty);

      // Dispose is idempotent and stays unbound.
      binding.dispose();
      expect(binding.isBound, isFalse);
    });

    test('bound binding forwards presence/status frames into snapshot', () {
      final client = _HookClient();
      addTearDown(client.dispose);
      final state = PresenceEventState();
      addTearDown(state.dispose);
      final binding = PresenceEventStateBinding(client: client, state: state);
      addTearDown(binding.dispose);

      var notifications = 0;
      state.addListener(() => notifications++);

      client.emitPresence(_presence);
      expect(state.snapshot.presenceOf('user-42')!.state, 'online');
      expect(state.snapshot.presenceOf('user-42')!.seq, 7);
      expect(state.snapshot.presenceOf('user-42')!.tsMs, 1700000000500);
      expect(state.snapshot.coreHealth, isNull);

      client.emitStatus(_status);
      expect(state.snapshot.coreHealth!.coreAvailable, isTrue);
      expect(state.snapshot.coreHealth!.storeAvailable, isTrue);
      expect(state.snapshot.coreHealth!.storeHealth, 'ok');
      expect(state.snapshot.coreHealth!.seq, 100);
      expect(state.snapshot.coreHealth!.tsMs, 1700000000700);
      // Presence survives a status update.
      expect(state.snapshot.presenceOf('user-42')!.state, 'online');
      expect(notifications, 2);
      expect(binding.isBound, isTrue);
    });

    test('after dispose, frames on the client no longer reach the state', () {
      final client = _HookClient();
      addTearDown(client.dispose);
      final state = PresenceEventState();
      addTearDown(state.dispose);
      final binding = PresenceEventStateBinding(client: client, state: state);

      client.emitPresence(_presence);
      expect(state.snapshot.presenceOf('user-42')!.state, 'online');

      binding.dispose();
      expect(binding.isBound, isFalse);

      client.emitPresence(
        const PresenceChangedData(
          subject: 'user-42',
          state: 'away',
          seq: 8,
          tsMs: 1700000000900,
        ),
      );
      client.emitStatus(_status);

      expect(state.snapshot.presenceOf('user-42')!.state, 'online');
      expect(state.snapshot.presenceOf('user-42')!.seq, 7);
      expect(state.snapshot.coreHealth, isNull);
    });

    test('independent bindings subscribe/unsubscribe independently', () {
      final client = _HookClient();
      addTearDown(client.dispose);
      final stateA = PresenceEventState();
      final stateB = PresenceEventState();
      addTearDown(stateA.dispose);
      addTearDown(stateB.dispose);

      final bindingA = PresenceEventStateBinding(client: client, state: stateA);
      final bindingB = PresenceEventStateBinding(client: client, state: stateB);
      addTearDown(bindingA.dispose);
      addTearDown(bindingB.dispose);

      expect(bindingA.isBound, isTrue);
      expect(bindingB.isBound, isTrue);
      expect(client.presenceHandlers, hasLength(2));

      client.emitPresence(_presence);
      expect(stateA.snapshot.presenceOf('user-42')!.seq, 7);
      expect(stateB.snapshot.presenceOf('user-42')!.seq, 7);

      bindingA.dispose();
      expect(bindingA.isBound, isFalse);
      expect(bindingB.isBound, isTrue);
      expect(client.presenceHandlers, hasLength(1));

      client.emitPresence(
        const PresenceChangedData(
          subject: 'user-42',
          state: 'away',
          seq: 8,
          tsMs: 1700000000900,
        ),
      );
      expect(stateA.snapshot.presenceOf('user-42')!.state, 'online');
      expect(stateB.snapshot.presenceOf('user-42')!.state, 'away');
    });
  });
}
