// Pending-permission queue on AcpStatusScreen: a crafted `acp.event`
// permission frame renders a card, tapping a decision emits the typed
// `acp.answer_permission` RPC, and the daemon reply drives card removal
// (success / unknown-request) or keeps the card with inline error text
// (generic RPC failure). Real DaemonClient over an in-memory transport.

import 'dart:async';
import 'dart:convert';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/modules/acp_status_screen.dart';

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

/// Minimal in-memory transport: frames are delivered explicitly by the test.
class _FakeTransport implements DaemonTransport {
  final StreamController<String> _messages = StreamController<String>.broadcast(
    sync: true,
  );
  final StreamController<Object> _errors = StreamController<Object>.broadcast(
    sync: true,
  );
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

/// Connect a client over a fake transport and complete its auth handshake.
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

String _permissionEvent(String requestId) => jsonEncode(<String, dynamic>{
  'type': 'event',
  'topic': 'acp.event',
  'data': <String, dynamic>{
    'kind': 'permission',
    'sessionId': 's1',
    'seq': 1,
    'ts_ms': 1700000000000,
    'requestId': requestId,
    'toolCall': <String, dynamic>{
      'title': 'edit_file',
      'kind': 'edit',
      'rawInput': <String, dynamic>{'path': 'lib/main.dart'},
    },
    'options': <Map<String, dynamic>>[
      <String, dynamic>{
        'optionId': 'allow_once',
        'name': 'Allow once',
        'kind': 'allow_once',
      },
      <String, dynamic>{
        'optionId': 'reject_once',
        'name': 'Reject once',
        'kind': 'reject_once',
      },
    ],
  },
});

Map<String, dynamic>? _lastAnswerFrame(_FakeTransport fake) {
  for (final raw in fake.sent.reversed) {
    final frame = jsonDecode(raw) as Map<String, dynamic>;
    if (frame['action'] == 'acp.answer_permission') return frame;
  }
  return null;
}

void _replyAnswer(
  _FakeTransport fake,
  Map<String, dynamic> frame, {
  required bool ok,
  String? errorMessage,
}) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'acp.answer_permission',
      'ok': ok,
      if (ok)
        'data': <String, dynamic>{
          'ok': true,
          'requestId': (frame['payload'] as Map<String, dynamic>)['requestId'],
          'decision': (frame['payload'] as Map<String, dynamic>)['decision'],
        },
      if (!ok)
        'error': <String, dynamic>{
          'code': 'rpc_error',
          'message': errorMessage,
        },
      'id': frame['id'],
    }),
  );
}

Future<(DaemonClient, _FakeTransport)> _widgetClient(
  WidgetTester tester,
) async {
  final connected = await tester.runAsync(_connectedClient);
  return connected!;
}

Future<void> _pumpScreen(
  WidgetTester tester,
  DaemonClient client,
  _FakeTransport fake,
) async {
  final view = tester.view;
  view.physicalSize = const Size(1200, 12000);
  view.devicePixelRatio = 1;
  addTearDown(view.resetPhysicalSize);
  addTearDown(view.resetDevicePixelRatio);
  await tester.pumpWidget(MaterialApp(home: AcpStatusScreen(client: client)));
  await tester.pump();
  // initState fires acp.list_agents; reply so its RPC timeout timer clears.
  for (final raw in fake.sent) {
    final frame = jsonDecode(raw) as Map<String, dynamic>;
    if (frame['action'] == 'acp.list_agents') {
      fake.receive(
        jsonEncode(<String, dynamic>{
          'type': 'rpc',
          'action': 'acp.list_agents',
          'ok': true,
          'data': <String, dynamic>{'agents': <dynamic>[]},
          'id': frame['id'],
        }),
      );
    }
  }
  await tester.pump();
}

Future<void> _disposeClient(WidgetTester tester, DaemonClient client) async {
  await tester.runAsync(() async => client.dispose());
}

void main() {
  testWidgets('permission event renders a card and Allow answers it', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    fake.receive(_permissionEvent('req-1'));
    await tester.pump();

    expect(find.text('Pending permissions (1)'), findsOneWidget);
    expect(find.text('edit_file'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Allow once'), findsOneWidget);
    expect(
      find.widgetWithText(OutlinedButton, 'Allow for session'),
      findsOneWidget,
    );
    expect(find.widgetWithText(TextButton, 'Reject'), findsOneWidget);

    await tester.tap(find.widgetWithText(FilledButton, 'Allow once'));
    await tester.pump();

    final frame = _lastAnswerFrame(fake);
    expect(frame, isNotNull);
    expect(frame!['payload'], <String, dynamic>{
      'requestId': 'req-1',
      'decision': 'allow_once',
    });

    _replyAnswer(fake, frame, ok: true);
    await tester.pump();
    await tester.pump();

    expect(find.text('Pending permissions (1)'), findsNothing);
    expect(find.text('Allowed edit_file once.'), findsOneWidget);
  });

  testWidgets('duplicate permission events are deduped by requestId', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    fake.receive(_permissionEvent('req-1'));
    await tester.pump();
    fake.receive(_permissionEvent('req-1'));
    await tester.pump();

    expect(find.text('Pending permissions (1)'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Allow once'), findsOneWidget);
  });

  testWidgets('unknown-request error removes the card with a notice', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    fake.receive(_permissionEvent('req-1'));
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Allow once'));
    await tester.pump();

    final frame = _lastAnswerFrame(fake);
    expect(frame, isNotNull);
    _replyAnswer(
      fake,
      frame!,
      ok: false,
      errorMessage: 'no pending permission request with id req-1',
    );
    await tester.pump();
    await tester.pump();

    expect(find.text('Pending permissions (1)'), findsNothing);
    expect(
      find.text('That request was already answered or timed out.'),
      findsOneWidget,
    );
  });

  testWidgets('generic RPC error keeps the card with inline error text', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    fake.receive(_permissionEvent('req-1'));
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Allow once'));
    await tester.pump();

    final frame = _lastAnswerFrame(fake);
    expect(frame, isNotNull);
    _replyAnswer(fake, frame!, ok: false, errorMessage: 'boom');
    await tester.pump();
    await tester.pump();

    expect(find.text('Pending permissions (1)'), findsOneWidget);
    expect(
      find.text('Connection failed. Check the daemon and retry.'),
      findsOneWidget,
    );
    final button = tester.widget<FilledButton>(
      find.widgetWithText(FilledButton, 'Allow once'),
    );
    expect(button.onPressed, isNotNull);
  });
}
