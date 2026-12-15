// Pending-permission queue on AcpStatusScreen: a crafted `acp.event`
// permission frame renders a card, tapping a decision emits the typed
// `acp.answer_permission` RPC, and the daemon reply drives card removal
// (success / unknown-request) or keeps the card with inline error text
// (generic RPC failure). Real DaemonClient over an in-memory transport.

import 'dart:async';
import 'dart:convert';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';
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

String _permissionEventWithKinds(
  String requestId,
  List<String> optionKinds,
) => jsonEncode(<String, dynamic>{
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
      for (final optionKind in optionKinds)
        <String, dynamic>{
          'optionId': optionKind,
          'name': optionKind,
          'kind': optionKind,
        },
    ],
  },
});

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

List<Map<String, dynamic>> _framesForAction(
  _FakeTransport fake,
  String action,
) => fake.sent
    .map((raw) => jsonDecode(raw) as Map<String, dynamic>)
    .where((frame) => frame['action'] == action)
    .toList();

List<Map<String, dynamic>> _answerFrames(_FakeTransport fake) =>
    _framesForAction(fake, 'acp.answer_permission');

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

  testWidgets('overlapping answers keep independent busy state', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    fake.receive(_permissionEvent('req-1'));
    fake.receive(_permissionEvent('req-2'));
    await tester.pump();
    expect(find.text('Pending permissions (2)'), findsOneWidget);

    // Answer req-1 (allow_session) and req-2 (reject) concurrently.
    await tester.tap(
      find.widgetWithText(OutlinedButton, 'Allow for session').first,
    );
    await tester.pump();
    final firstFrame = _lastAnswerFrame(fake);
    expect(firstFrame, isNotNull);
    expect(firstFrame!['payload'], <String, dynamic>{
      'requestId': 'req-1',
      'decision': 'allow_session',
    });
    expect(
      tester
          .widget<OutlinedButton>(
            find.widgetWithText(OutlinedButton, 'Allow for session').first,
          )
          .onPressed,
      isNull,
    );
    expect(
      tester
          .widget<TextButton>(
            find.widgetWithText(TextButton, 'Reject').last,
          )
          .onPressed,
      isNotNull,
    );

    // Invoke req-2's Reject callback twice before any rebuild: the
    // synchronous in-flight guard must allow exactly one RPC for it.
    final reject = tester
        .widget<TextButton>(find.widgetWithText(TextButton, 'Reject').last)
        .onPressed!;
    reject();
    reject();
    await tester.pump();
    expect(_answerFrames(fake), hasLength(2));
    final secondFrame = _lastAnswerFrame(fake);
    expect(secondFrame, isNotNull);
    expect(secondFrame!['payload'], <String, dynamic>{
      'requestId': 'req-2',
      'decision': 'reject',
    });

    // Resolve req-2 first (reverse order). req-1 must stay disabled.
    _replyAnswer(fake, secondFrame, ok: true);
    await tester.pump();
    await tester.pump();
    expect(find.text('Pending permissions (1)'), findsOneWidget);
    expect(find.textContaining('req-2'), findsNothing);
    expect(find.textContaining('req-1'), findsOneWidget);
    expect(find.text('Rejected edit_file.'), findsOneWidget);
    expect(
      tester
          .widget<FilledButton>(
            find.widgetWithText(FilledButton, 'Allow once'),
          )
          .onPressed,
      isNull,
    );

    // Fail req-1: its card stays with inline error, buttons re-enable,
    // and no extra RPC was emitted for the duplicate tap above.
    _replyAnswer(fake, firstFrame, ok: false, errorMessage: 'boom');
    await tester.pump();
    await tester.pump();
    expect(find.text('Pending permissions (1)'), findsOneWidget);
    expect(
      find.text('Connection failed. Check the daemon and retry.'),
      findsOneWidget,
    );
    expect(
      tester
          .widget<FilledButton>(
            find.widgetWithText(FilledButton, 'Allow once'),
          )
          .onPressed,
      isNotNull,
    );
    expect(_answerFrames(fake), hasLength(2));

    // Independent retry of req-1 succeeds.
    await tester.tap(find.widgetWithText(FilledButton, 'Allow once'));
    await tester.pump();
    expect(_answerFrames(fake), hasLength(3));
    final retryFrame = _lastAnswerFrame(fake);
    expect(retryFrame, isNotNull);
    expect(retryFrame!['payload'], <String, dynamic>{
      'requestId': 'req-1',
      'decision': 'allow_once',
    });
    _replyAnswer(fake, retryFrame, ok: true);
    await tester.pump();
    await tester.pump();
    expect(find.text('Pending permissions (1)'), findsNothing);
    expect(find.text('Allowed edit_file once.'), findsOneWidget);
  });

  testWidgets('run survives the standard RPC timeout awaiting approval', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    // TextFields in order: agent command, args, prompt, session id.
    await tester.enterText(find.byType(TextField).at(0), 'fake-agent');
    await tester.enterText(find.byType(TextField).at(2), 'hello agent');
    await tester.tap(find.widgetWithText(FilledButton, 'Run'));
    await tester.pump();

    final runFrames = _framesForAction(fake, 'acp.run');
    expect(runFrames, hasLength(1));
    final runFrame = runFrames.single;
    expect(
      runFrame['payload'],
      containsPair('permission_policy', 'prompt'),
    );

    // Advance fake time past the standard RPC timeout (this client is
    // configured with 2s; the production default is 15s). The run must
    // still be in flight, not timed out client-side.
    await tester.pump(const Duration(seconds: 16));
    expect(find.textContaining('timed out'), findsNothing);
    expect(
      tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, 'Run'))
          .onPressed,
      isNull,
    );

    fake.receive(_permissionEvent('req-run'));
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Allow once'));
    await tester.pump();
    final answerFrame = _lastAnswerFrame(fake);
    expect(answerFrame, isNotNull);
    _replyAnswer(fake, answerFrame!, ok: true);
    await tester.pump();
    await tester.pump();
    expect(find.text('Pending permissions (1)'), findsNothing);
    expect(find.text('Allowed edit_file once.'), findsOneWidget);

    // Final result arrives on the original run RPC.
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.run',
        'ok': true,
        'data': <String, dynamic>{
          'sessionId': 's1',
          'stopReason': 'end_turn',
          'finalText': 'run finished',
        },
        'id': runFrame['id'],
      }),
    );
    await tester.pump();
    await tester.pump();
    expect(find.text('run finished'), findsOneWidget);
    expect(find.textContaining('timed out'), findsNothing);
  });

  testWidgets('allow_always-only options leave Reject enabled', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    fake.receive(
      _permissionEventWithKinds('req-always', <String>['allow_always']),
    );
    await tester.pump();

    expect(
      find.text('No one-time approval offered. Only Reject is available.'),
      findsOneWidget,
    );
    expect(
      tester
          .widget<FilledButton>(
            find.widgetWithText(FilledButton, 'Allow once'),
          )
          .onPressed,
      isNull,
    );
    expect(
      tester
          .widget<OutlinedButton>(
            find.widgetWithText(OutlinedButton, 'Allow for session'),
          )
          .onPressed,
      isNull,
    );
    expect(
      tester
          .widget<TextButton>(find.widgetWithText(TextButton, 'Reject'))
          .onPressed,
      isNotNull,
    );

    await tester.tap(find.widgetWithText(TextButton, 'Reject'));
    await tester.pump();
    expect(_answerFrames(fake), hasLength(1));
    final frame = _lastAnswerFrame(fake);
    expect(frame, isNotNull);
    expect(frame!['payload'], <String, dynamic>{
      'requestId': 'req-always',
      'decision': 'reject',
    });

    _replyAnswer(fake, frame, ok: true);
    await tester.pump();
    await tester.pump();
    expect(find.text('Pending permissions (1)'), findsNothing);
    expect(find.text('Rejected edit_file.'), findsOneWidget);
  });

  testWidgets('second queued prompt remains answerable after first is rejected', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    fake.receive(_permissionEvent('req-1'));
    fake.receive(_permissionEvent('req-2'));
    await tester.pump();
    expect(find.text('Pending permissions (2)'), findsOneWidget);

    await tester.tap(find.widgetWithText(TextButton, 'Reject').first);
    await tester.pump();
    final rejectFrame = _lastAnswerFrame(fake);
    expect(rejectFrame, isNotNull);
    expect(rejectFrame!['payload'], <String, dynamic>{
      'requestId': 'req-1',
      'decision': 'reject',
    });
    _replyAnswer(fake, rejectFrame, ok: true);
    await tester.pump();
    await tester.pump();
    expect(find.text('Pending permissions (1)'), findsOneWidget);
    expect(find.text('Rejected edit_file.'), findsOneWidget);

    await tester.tap(find.widgetWithText(FilledButton, 'Allow once'));
    await tester.pump();
    final allowFrame = _lastAnswerFrame(fake);
    expect(allowFrame, isNotNull);
    expect(allowFrame!['payload'], <String, dynamic>{
      'requestId': 'req-2',
      'decision': 'allow_once',
    });
    _replyAnswer(fake, allowFrame, ok: true);
    await tester.pump();
    await tester.pump();
    expect(find.text('Pending permissions (1)'), findsNothing);
    expect(find.text('Allowed edit_file once.'), findsOneWidget);
  });
}
