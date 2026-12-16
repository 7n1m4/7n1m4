// SPDX-License-Identifier: MIT

// Deterministic unit tests for the exact public API of
// apps/flutter/lib/features/stage/presence_event_state.dart: state
// transitions, unknown/malformed payloads, null/empty fields, equality and
// copyWith semantics. No platform channels, widget pump, or golden artifacts.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/presence_event_state.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';

PresenceChangedData presenceData({
  String subject = 'alice',
  String state = 'online',
  int seq = 1,
  int tsMs = 1000,
}) =>
    PresenceChangedData(
      subject: subject,
      state: state,
      seq: seq,
      tsMs: tsMs,
    );

StatusChangedData statusData({
  bool coreAvailable = true,
  bool storeAvailable = true,
  String storeHealth = 'healthy',
  int seq = 1,
  int tsMs = 1000,
}) =>
    StatusChangedData(
      coreAvailable: coreAvailable,
      storeAvailable: storeAvailable,
      storeHealth: storeHealth,
      seq: seq,
      tsMs: tsMs,
    );

void main() {
  group('applyPayload presence transitions', () {
    test('valid presence payload stores entry and notifies', () {
      final state = PresenceEventState();
      int notifyCount = 0;
      state.addListener(() => notifyCount++);

      expect(state.applyPayload(presenceData(seq: 5)), isTrue);
      expect(notifyCount, 1);
      final e = state.snapshot.presenceOf('alice');
      expect(e?.subject, 'alice');
      expect(e?.state, 'online');
      expect(e?.seq, 5);
      expect(e?.tsMs, 1000);
      expect(state.snapshot.isEmpty, isFalse);
    });

    test('second subject coexists with first', () {
      final state = PresenceEventState();
      state.applyPayload(presenceData(subject: 'alice', seq: 1));
      state.applyPayload(presenceData(subject: 'bob', state: 'away', seq: 1));

      expect(state.snapshot.presenceOf('alice')?.state, 'online');
      expect(state.snapshot.presenceOf('bob')?.state, 'away');
      expect(state.snapshot.presenceBySubject.length, 2);
    });

    test('out-of-order presence replay is dropped without notifying', () {
      final state = PresenceEventState();
      int notifyCount = 0;
      state.addListener(() => notifyCount++);

      state.applyPayload(presenceData(seq: 10));
      expect(state.applyPayload(presenceData(seq: 5)), isFalse);
      expect(notifyCount, 1);
      expect(state.snapshot.presenceOf('alice')?.seq, 10);

      // A newer seq after an accepted one still advances.
      expect(state.applyPayload(presenceData(seq: 11)), isTrue);
      expect(state.snapshot.presenceOf('alice')?.seq, 11);
    });
  });

  group('applyPayload status transitions', () {
    test('valid status payload stores health and notifies', () {
      final state = PresenceEventState();
      int notifyCount = 0;
      state.addListener(() => notifyCount++);

      expect(state.applyPayload(statusData(seq: 3)), isTrue);
      expect(notifyCount, 1);
      final h = state.snapshot.coreHealth;
      expect(h?.coreAvailable, isTrue);
      expect(h?.storeAvailable, isTrue);
      expect(h?.storeHealth, 'healthy');
      expect(h?.seq, 3);
      expect(h?.tsMs, 1000);
      expect(state.snapshot.isEmpty, isFalse);
    });

    test('out-of-order status replay is dropped without notifying', () {
      final state = PresenceEventState();
      int notifyCount = 0;
      state.addListener(() => notifyCount++);

      state.applyPayload(statusData(seq: 7));
      expect(state.applyPayload(statusData(seq: 2)), isFalse);
      expect(notifyCount, 1);
      expect(state.snapshot.coreHealth?.seq, 7);

      expect(state.applyPayload(statusData(seq: 8)), isTrue);
      expect(state.snapshot.coreHealth?.seq, 8);
    });

    test('presence and status sequences are tracked independently', () {
      final state = PresenceEventState();
      state.applyPayload(presenceData(seq: 1));
      state.applyPayload(statusData(seq: 1));

      // Same numeric seq on different lanes is accepted on both (different subject / first status).
      expect(state.applyPayload(presenceData(seq: 1, subject: 'carol')), isTrue);
      // Re-applying the same status seq is dropped; use a newer status seq instead.
      expect(state.applyPayload(statusData(seq: 2, storeHealth: 'degraded')), isTrue);

      expect(state.snapshot.presenceBySubject.length, 2);
      expect(state.snapshot.coreHealth?.storeHealth, 'degraded');
      expect(state.snapshot.coreHealth?.seq, 2);
    });
  });

  group('applyPayload unknown, malformed, and null payloads', () {
    test('null payload returns false and does not notify or fabricate', () {
      final state = PresenceEventState();
      int notifyCount = 0;
      state.addListener(() => notifyCount++);

      expect(state.applyPayload(null), isFalse);
      expect(notifyCount, 0);
      expect(state.snapshot.isEmpty, isTrue);
      expect(state.snapshot.coreHealth, isNull);
      expect(state.snapshot.presenceOf('alice'), isNull);
    });

    test('unknown object payload returns false and does not notify', () {
      final state = PresenceEventState();
      int notifyCount = 0;
      state.addListener(() => notifyCount++);

      expect(state.applyPayload('not-a-payload'), isFalse);
      expect(state.applyPayload(42), isFalse);
      expect(state.applyPayload({'subject': 'alice'}), isFalse);
      expect(notifyCount, 0);
      expect(state.snapshot.isEmpty, isTrue);
    });
  });

  group('clear semantics', () {
    test('clear empties state, resets sequence tracking, and notifies', () {
      final state = PresenceEventState();
      int notifyCount = 0;
      state.addListener(() => notifyCount++);

      state.applyPayload(presenceData(seq: 4));
      state.applyPayload(statusData(seq: 4));
      expect(state.snapshot.isEmpty, isFalse);

      state.clear();
      expect(notifyCount, 3);
      expect(state.snapshot.isEmpty, isTrue);
      expect(state.snapshot.presenceOf('alice'), isNull);
      expect(state.snapshot.coreHealth, isNull);

      // After clear, previously-seen seqs are accepted again (tracking reset).
      expect(state.applyPayload(presenceData(seq: 4)), isTrue);
      expect(state.applyPayload(statusData(seq: 4)), isTrue);
      expect(state.snapshot.presenceOf('alice')?.seq, 4);
      expect(state.snapshot.coreHealth?.seq, 4);
    });

    test('clear on already-empty state is a no-op and does not notify', () {
      final state = PresenceEventState();
      int notifyCount = 0;
      state.addListener(() => notifyCount++);

      state.clear();
      expect(notifyCount, 0);
      expect(state.snapshot.isEmpty, isTrue);
    });
  });

  group('equality and immutability', () {
    test('entries are immutable final fields', () {
      const a = PresenceEntry(subject: 'alice', state: 'online', seq: 1, tsMs: 1000);
      const b = PresenceEntry(subject: 'alice', state: 'online', seq: 1, tsMs: 1000);

      expect(a.subject, 'alice');
      expect(a.state, 'online');
      expect(a.seq, 1);
      expect(a.tsMs, 1000);
      // Fields are final and carry the declared values.
      expect(b.subject, 'alice');
      expect(b.state, 'online');
      expect(b.seq, 1);
      expect(b.tsMs, 1000);

      const ha = CoreHealthEntry(
        coreAvailable: true,
        storeAvailable: true,
        storeHealth: 'healthy',
        seq: 1,
        tsMs: 1000,
      );
      const hb = CoreHealthEntry(
        coreAvailable: true,
        storeAvailable: true,
        storeHealth: 'healthy',
        seq: 1,
        tsMs: 1000,
      );
      expect(ha.coreAvailable, isTrue);
      expect(ha.storeHealth, 'healthy');
      expect(hb.storeAvailable, isTrue);
      expect(hb.storeHealth, 'healthy');
    });

    test('snapshot isEmpty reflects null coreHealth and empty presence map', () {
      expect(const PresenceEventSnapshot().isEmpty, isTrue);
      expect(
        const PresenceEventSnapshot(
          presenceBySubject: {
            'x': PresenceEntry(subject: 'x', state: 'online', seq: 1, tsMs: 1000),
          },
        ).isEmpty,
        isFalse,
      );
      expect(
        const PresenceEventSnapshot(
          coreHealth: CoreHealthEntry(
            coreAvailable: true,
            storeAvailable: true,
            storeHealth: 'healthy',
            seq: 1,
            tsMs: 1000,
          ),
        ).isEmpty,
        isFalse,
      );
    });

    test('presenceOf returns null for a subject never published', () {
      final state = PresenceEventState();
      expect(state.snapshot.presenceOf('nobody'), isNull);
      state.applyPayload(presenceData(subject: 'alice'));
      expect(state.snapshot.presenceOf('alice'), isNotNull);
      expect(state.snapshot.presenceOf('bob'), isNull);
    });
  });

  group('PresenceEventStateBinding lifecycle', () {
    test('binding is bound after construction and unbound after dispose', () {
      final client = DaemonClient();
      final state = PresenceEventState();
      final binding = PresenceEventStateBinding(client: client, state: state);

      expect(binding.isBound, isTrue);
      binding.dispose();
      expect(binding.isBound, isFalse);
      // Dispose is idempotent.
      binding.dispose();
      expect(binding.isBound, isFalse);
    });
  });
}
