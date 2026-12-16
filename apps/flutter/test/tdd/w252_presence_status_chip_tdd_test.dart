// SPDX-License-Identifier: MIT
// W252: line-83 sort comparator — multiple subjects fed unsorted must
// render in subject-sorted order, plus empty/single/duplicate behavior.

import 'dart:async';
import 'dart:convert';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/presence_status_chip.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

final Map<String, dynamic> _healthyCore = <String, dynamic>{
  'app': 'anima-daemon',
  'version': '0.1.0',
  'coreAvailable': true,
  'storeAvailable': true,
  'storeHealth': 'ok',
  'protocol': 'airi-channel/1',
  'sessionCount': 0,
  'messageCount': 0,
};

class _FakeTransport implements DaemonTransport {
  final StreamController<String> _messages =
      StreamController<String>.broadcast(sync: true);
  final StreamController<Object> _errors =
      StreamController<Object>.broadcast(sync: true);
  final List<String> sent = <String>[];

  @override
  Stream<String> get messages => _messages.stream;
  @override
  Stream<Object> get errors => _errors.stream;
  @override
  bool get isConnected => true;
  @override
  Future<void> connect(Uri endpoint) async {}
  @override
  void send(String frame) => sent.add(frame);
  @override
  Future<void> close() async {}
  @override
  void dispose() {
    _messages.close();
    _errors.close();
  }

  void receive(String frame) => _messages.add(frame);
}

Future<(DaemonClient, _FakeTransport)> _connectedClient() async {
  final fake = _FakeTransport();
  final client = DaemonClient(
    transportFactory: () => fake,
    authTimeout: const Duration(seconds: 2),
    rpcTimeout: const Duration(seconds: 2),
  );
  final connecting = client.connect(const ConnectionSettings(authToken: 'tok'));
  await _pump();
  fake.receive('{"type":"auth","ok":true}');
  await _pump();
  final probe = jsonDecode(fake.sent[1]) as Map<String, dynamic>;
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'core.status',
      'ok': true,
      'data': _healthyCore,
      'id': probe['id'],
    }),
  );
  await connecting;
  return (client, fake);
}

Future<(DaemonClient, _FakeTransport)> _widgetClient(
  WidgetTester tester,
) async {
  final connected = await tester.runAsync(_connectedClient);
  return connected!;
}

Future<void> _pumpWidget(WidgetTester tester, DaemonClient client) async {
  await tester.pumpWidget(
    MaterialApp(home: Scaffold(body: PresenceStatusChip(client: client))),
  );
}

Future<void> _sendPresence(
  WidgetTester tester,
  _FakeTransport fake,
  String subject,
  String state,
  int seq,
) async {
  fake.receive(
    '{"type":"event","topic":"presence.changed","data":'
    '{"seq":$seq,"state":"$state","subject":"$subject",'
    '"ts_ms":${1700000000000 + seq}}}',
  );
  await tester.pump();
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
  testWidgets('multiple subjects fed unsorted render sorted by subject', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => tester.runAsync(() async => client.dispose()));
    await _pumpWidget(tester, client);

    // Deliberately reverse-alphabetical arrival order.
    await _sendPresence(tester, fake, 'zeta-peer', 'away', 1);
    await _sendPresence(tester, fake, 'middle-peer', 'online', 1);
    await _sendPresence(tester, fake, 'alpha-peer', 'busy', 1);

    expect(find.text('alpha-peer: busy'), findsOneWidget);
    expect(find.text('middle-peer: online'), findsOneWidget);
    expect(find.text('zeta-peer: away'), findsOneWidget);
    expect(
      _visibleOrder(tester, [
        'zeta-peer: away',
        'middle-peer: online',
        'alpha-peer: busy',
      ]),
      <String>['alpha-peer: busy', 'middle-peer: online', 'zeta-peer: away'],
    );
  });

  testWidgets('new subject inserted mid-alphabet lands in sorted slot', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => tester.runAsync(() async => client.dispose()));
    await _pumpWidget(tester, client);

    await _sendPresence(tester, fake, 'delta', 'offline', 5);
    await _sendPresence(tester, fake, 'bravo', 'online', 5);
    await _sendPresence(tester, fake, 'charlie', 'away', 5);
    await _sendPresence(tester, fake, 'alpha', 'busy', 5);

    expect(
      _visibleOrder(tester, [
        'delta: offline',
        'bravo: online',
        'charlie: away',
        'alpha: busy',
      ]),
      <String>['alpha: busy', 'bravo: online', 'charlie: away', 'delta: offline'],
    );
  });

  testWidgets('single subject renders alone with no extra entries', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => tester.runAsync(() async => client.dispose()));
    await _pumpWidget(tester, client);

    await _sendPresence(tester, fake, 'only-peer', 'online', 3);

    expect(find.text('only-peer: online'), findsOneWidget);
    // Exactly label + the one subject text in the chip.
    expect(find.byType(Text), findsNWidgets(2));
  });

  testWidgets('empty snapshot renders only the static label', (tester) async {
    final (client, _) = await _widgetClient(tester);
    addTearDown(() => tester.runAsync(() async => client.dispose()));
    await _pumpWidget(tester, client);

    expect(find.text('Presence'), findsOneWidget);
    expect(find.byType(Text), findsOneWidget);
    expect(find.textContaining(': '), findsNothing);
  });

  testWidgets('duplicate subject updates in place, keeping sorted position', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => tester.runAsync(() async => client.dispose()));
    await _pumpWidget(tester, client);

    await _sendPresence(tester, fake, 'zeta', 'online', 1);
    await _sendPresence(tester, fake, 'alpha', 'online', 1);
    // Duplicate subject, newer seq: state changes, no second entry.
    await _sendPresence(tester, fake, 'zeta', 'away', 2);

    expect(find.text('zeta: away'), findsOneWidget);
    expect(find.text('zeta: online'), findsNothing);
    expect(find.text('alpha: online'), findsOneWidget);
    expect(
      _visibleOrder(tester, ['zeta: away', 'alpha: online']),
      <String>['alpha: online', 'zeta: away'],
    );

    // Stale duplicate (non-increasing seq) must not clobber newer state.
    await _sendPresence(tester, fake, 'zeta', 'busy', 2);
    expect(find.text('zeta: busy'), findsNothing);
    expect(find.text('zeta: away'), findsOneWidget);
  });

  testWidgets('case-distinct subjects sort by code-unit order', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => tester.runAsync(() async => client.dispose()));
    await _pumpWidget(tester, client);

    await _sendPresence(tester, fake, 'beta', 'online', 1);
    await _sendPresence(tester, fake, 'Alpha', 'online', 1);
    await _sendPresence(tester, fake, 'alpha', 'away', 1);

    // String.compareTo is code-unit order: 'Alpha' < 'alpha' < 'beta'.
    expect(
      _visibleOrder(tester, [
        'beta: online',
        'Alpha: online',
        'alpha: away',
      ]),
      <String>['Alpha: online', 'alpha: away', 'beta: online'],
    );
  });
}
