// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/ui/status_bits.dart';

import '../../test/support/fakes.dart';

void main() {
  // Every DaemonConnectionState -> (visible label, dot colour).
  // authenticating/reconnecting are the missed branches: both must render
  // amberAccent like connecting, with their own labels.
  const cases = <(DaemonConnectionState, String, Color)>[
    (DaemonConnectionState.connected, 'Connected', Colors.greenAccent),
    (DaemonConnectionState.connecting, 'Connecting', Colors.amberAccent),
    (DaemonConnectionState.authenticating, 'Authenticating', Colors.amberAccent),
    (DaemonConnectionState.reconnecting, 'Reconnecting', Colors.amberAccent),
    (DaemonConnectionState.failed, 'Failed', Colors.redAccent),
    (DaemonConnectionState.disconnected, 'Disconnected', Colors.grey),
  ];

  test('table covers every DaemonConnectionState exactly once', () {
    final states = cases.map((c) => c.$1).toList();
    expect(states, hasLength(DaemonConnectionState.values.length));
    expect(states.toSet(), DaemonConnectionState.values.toSet());
    final amberLabels = cases.where((c) => c.$3 == Colors.amberAccent).map((c) => c.$2).toList();
    expect(amberLabels, ['Connecting', 'Authenticating', 'Reconnecting']);
    expect(amberLabels.toSet(), hasLength(3));
  });

  for (final (state, label, color) in cases) {
    testWidgets('badge renders $state as "$label" with $color dot', (tester) async {
      final handle = tester.ensureSemantics();
      final client = FakeChatClient();
      try {
        await tester.pumpWidget(MaterialApp(
          home: Scaffold(body: ConnectionBadge(client: client)),
        ));
        client.emitStatus(state);
        await tester.pumpAndSettle();

        expect(find.text(label), findsOneWidget);
        for (final (_, otherLabel, _) in cases) {
          if (otherLabel != label) {
            expect(find.text(otherLabel), findsNothing, reason: 'only "$label" visible');
          }
        }
        final icon = tester.widget<Icon>(find.byIcon(Icons.circle));
        expect(icon.size, 10);
        expect(icon.color, color);

        final nodes = find.semantics.byLabel('Connection $label').evaluate();
        expect(nodes, hasLength(1));
        expect(nodes.single.flagsCollection.isLiveRegion, isTrue);
      } finally {
        handle.dispose();
        client.dispose();
      }
    });
  }

  testWidgets('authenticating -> reconnecting transition replaces label, colour stays amber',
      (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(body: ConnectionBadge(client: client)),
    ));

    client.emitStatus(DaemonConnectionState.authenticating);
    await tester.pumpAndSettle();
    expect(find.text('Authenticating'), findsOneWidget);
    expect(tester.widget<Icon>(find.byIcon(Icons.circle)).color, Colors.amberAccent);

    client.emitStatus(DaemonConnectionState.reconnecting);
    await tester.pumpAndSettle();
    expect(find.text('Reconnecting'), findsOneWidget);
    expect(find.text('Authenticating'), findsNothing);
    expect(tester.widget<Icon>(find.byIcon(Icons.circle)).color, Colors.amberAccent);
  });

  testWidgets('badge text is labelMedium-coloured in dark theme', (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(MaterialApp(
      theme: ThemeData.dark(),
      home: Scaffold(body: ConnectionBadge(client: client)),
    ));
    client.emitStatus(DaemonConnectionState.connected);
    await tester.pumpAndSettle();

    final text = tester.widget<Text>(find.text('Connected'));
    expect(text.style?.color, ThemeData.dark().textTheme.labelMedium?.color);
  });

  testWidgets('badge text is labelMedium-coloured in light theme', (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(MaterialApp(
      theme: ThemeData.light(),
      home: Scaffold(body: ConnectionBadge(client: client)),
    ));
    client.emitStatus(DaemonConnectionState.connected);
    await tester.pumpAndSettle();

    final text = tester.widget<Text>(find.text('Connected'));
    expect(text.style?.color, ThemeData.light().textTheme.labelMedium?.color);
  });
}
