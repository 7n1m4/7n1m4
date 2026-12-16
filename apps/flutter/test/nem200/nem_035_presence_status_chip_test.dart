// SPDX-License-Identifier: MIT
// nem200: edge cases for PresenceStatusChip (presence_status_chip.dart public API).
// Covers empty snapshot, presence rendering, core-health rendering, theme
// readability, and disconnect clearing — all against the real widget with a
// deterministic fake DaemonClient (no live daemon, no wire frames).

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/presence_status_chip.dart';

/// Deterministic double: captures the typed presence/status hooks the widget's
/// binding registers and exposes a controllable statusStream.
class _ChipClient extends DaemonClient {
  _ChipClient() : super(transportFactory: () => throw StateError('no transport'));

  final StreamController<DaemonStatus> _status =
      StreamController<DaemonStatus>.broadcast();
  final List<void Function(PresenceChangedData)> presenceHandlers = [];
  final List<void Function(StatusChangedData)> statusHandlers = [];

  @override
  Stream<DaemonStatus> get statusStream => _status.stream;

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

  void emitConnectionState(DaemonConnectionState state) {
    _status.add(DaemonStatus(state: state));
  }

  @override
  void dispose() {
    _status.close();
    super.dispose();
  }
}

const _presenceAlice = PresenceChangedData(
  subject: 'alice',
  state: 'online',
  seq: 1,
  tsMs: 1700000000000,
);
const _healthy = StatusChangedData(
  coreAvailable: true,
  storeAvailable: true,
  storeHealth: 'ok',
  seq: 1,
  tsMs: 1700000000000,
);
const _unhealthy = StatusChangedData(
  coreAvailable: false,
  storeAvailable: true,
  storeHealth: 'degraded',
  seq: 2,
  tsMs: 1700000000001,
);

Future<void> _pumpWidget(WidgetTester tester, _ChipClient client) async {
  await tester.pumpWidget(
    MaterialApp(home: Scaffold(body: PresenceStatusChip(client: client))),
  );
}

/// Left-to-right (tie-broken top-to-bottom) visible order of [texts].
List<String> _visibleOrder(WidgetTester tester, List<String> texts) {
  final placed = texts.map((t) {
    final o = tester.getTopLeft(find.text(t));
    return (t, o.dy, o.dx);
  }).toList()
    ..sort((a, b) {
      final byRow = a.$2.compareTo(b.$2);
      return byRow != 0 ? byRow : a.$3.compareTo(b.$3);
    });
  return placed.map((e) => e.$1).toList();
}

void main() {
  testWidgets('empty snapshot renders only the static label', (tester) async {
    final client = _ChipClient();
    addTearDown(() => client.dispose());
    await _pumpWidget(tester, client);

    expect(find.byType(PresenceStatusChip), findsOneWidget);
    expect(find.text('Presence'), findsOneWidget);
    expect(find.textContaining(': '), findsNothing);
    expect(find.textContaining('Core:'), findsNothing);
  });

  testWidgets('multiple presence subjects render sorted by subject', (
    tester,
  ) async {
    final client = _ChipClient();
    addTearDown(() => client.dispose());
    await _pumpWidget(tester, client);

    // Deliberately reverse-alphabetical arrival order.
    client.emitPresence(const PresenceChangedData(
      subject: 'zeta',
      state: 'away',
      seq: 1,
      tsMs: 0,
    ));
    client.emitPresence(const PresenceChangedData(
      subject: 'alpha',
      state: 'busy',
      seq: 1,
      tsMs: 0,
    ));
    client.emitPresence(const PresenceChangedData(
      subject: 'middle',
      state: 'online',
      seq: 1,
      tsMs: 0,
    ));
    await tester.pump();

    expect(find.text('alpha: busy'), findsOneWidget);
    expect(find.text('middle: online'), findsOneWidget);
    expect(find.text('zeta: away'), findsOneWidget);
    expect(
      _visibleOrder(tester, <String>['alpha: busy', 'middle: online', 'zeta: away']),
      <String>['alpha: busy', 'middle: online', 'zeta: away'],
    );
  });

  testWidgets('core health dot and text reflect daemon health', (tester) async {
    final client = _ChipClient();
    addTearDown(() => client.dispose());
    await _pumpWidget(tester, client);

    client.emitStatus(_healthy);
    await tester.pump();
    expect(
      tester.widget<Icon>(find.byIcon(Icons.circle)).color,
      Colors.greenAccent,
    );
    expect(find.text('Core: true, store: true, health: ok'), findsOneWidget);

    client.emitStatus(_unhealthy);
    await tester.pump();
    expect(
      tester.widget<Icon>(find.byIcon(Icons.circle)).color,
      Colors.redAccent,
    );
    expect(
      find.text('Core: false, store: true, health: degraded'),
      findsOneWidget,
    );
  });

  testWidgets('label text color follows labelSmall in both themes', (tester) async {
    for (final theme in <ThemeData>[ThemeData.dark(), ThemeData.light()]) {
      final client = _ChipClient();
      addTearDown(() => client.dispose());
      await tester.pumpWidget(
        MaterialApp(
          theme: theme,
          home: Scaffold(body: PresenceStatusChip(client: client)),
        ),
      );
      final text = tester.widget<Text>(find.text('Presence'));
      final inContext = Theme.of(tester.element(find.text('Presence')));
      expect(text.style?.color, inContext.textTheme.labelSmall?.color);
    }
  });

  testWidgets('disconnection clears stale presence and health', (tester) async {
    final client = _ChipClient();
    addTearDown(() => client.dispose());
    await _pumpWidget(tester, client);

    client.emitPresence(_presenceAlice);
    client.emitStatus(_healthy);
    await tester.pumpAndSettle();
    expect(find.text('alice: online'), findsOneWidget);
    expect(find.textContaining('Core:'), findsOneWidget);

    client.emitConnectionState(DaemonConnectionState.disconnected);
    await tester.pumpAndSettle();
    expect(find.text('alice: online'), findsNothing);
    expect(find.textContaining('Core:'), findsNothing);
    // Static label survives; nothing is fabricated as offline/unhealthy.
    expect(find.text('Presence'), findsOneWidget);
  });
}
