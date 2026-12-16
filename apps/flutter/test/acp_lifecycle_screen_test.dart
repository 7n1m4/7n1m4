// SPDX-License-Identifier: MIT

// Session-management controls on AcpStatusScreen: load/resume/close/delete,
// mode, and config option actions drive the typed DaemonClient wrappers
// with the screen's session id; delete is confirmation-gated, refusals are
// surfaced honestly, and empty inputs are blocked locally. Real
// DaemonClient over an in-memory transport.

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

List<Map<String, dynamic>> _framesForAction(
  _FakeTransport fake,
  String action,
) => fake.sent
    .map((raw) => jsonDecode(raw) as Map<String, dynamic>)
    .where((frame) => frame['action'] == action)
    .toList();

Map<String, dynamic>? _lastFrameForAction(_FakeTransport fake, String action) {
  final frames = _framesForAction(fake, action);
  return frames.isEmpty ? null : frames.last;
}

void _replyOk(
  _FakeTransport fake,
  Map<String, dynamic> frame,
  Map<String, dynamic> data,
) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': frame['action'],
      'ok': true,
      'data': data,
      'id': frame['id'],
    }),
  );
}

void _replyError(
  _FakeTransport fake,
  Map<String, dynamic> frame,
  String message,
) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': frame['action'],
      'ok': false,
      'error': <String, dynamic>{'code': 'rpc_error', 'message': message},
      'id': frame['id'],
    }),
  );
}

Future<void> _enterSessionId(WidgetTester tester, String id) async {
  // TextFields in order: command, args, prompt, session id, mode id,
  // config id, config value.
  await tester.enterText(find.byType(TextField).at(3), id);
}

Future<void> _enterPrompt(WidgetTester tester, String text) async {
  await tester.enterText(find.byType(TextField).at(2), text);
}

void main() {
  testWidgets('Load invokes acp.load_session and shows the loaded session', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Load session'));
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.load_session');
    expect(frame, isNotNull);
    expect(frame!['payload'], <String, dynamic>{'session_id': 'sess-9'});

    _replyOk(fake, frame, <String, dynamic>{
      'sessionId': 'sess-9',
      'updateCount': 3,
      'updates': <dynamic>[],
      'modes': null,
      'configOptions': <dynamic>[],
    });
    await tester.pump();
    await tester.pump();

    expect(
      find.text('Loaded session sess-9 (3 update(s) replayed).'),
      findsOneWidget,
    );
  });

  testWidgets('Resume invokes acp.resume_session and shows success', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Resume session'));
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.resume_session');
    expect(frame, isNotNull);
    expect(frame!['payload'], <String, dynamic>{'session_id': 'sess-9'});

    _replyOk(fake, frame, <String, dynamic>{
      'sessionId': 'sess-9',
      'updateCount': 0,
      'updates': <dynamic>[],
      'modes': null,
      'configOptions': <dynamic>[],
    });
    await tester.pump();
    await tester.pump();

    expect(
      find.text('Resumed session sess-9 (0 update(s) replayed).'),
      findsOneWidget,
    );
  });

  testWidgets('Close acknowledged shows a concise success', (tester) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Close session'));
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.close_session');
    expect(frame, isNotNull);
    expect(frame!['payload'], <String, dynamic>{'session_id': 'sess-9'});

    _replyOk(fake, frame, <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'acknowledged': true,
      'refusal': null,
    });
    await tester.pump();
    await tester.pump();

    expect(find.text('Closed sess-9.'), findsOneWidget);
  });

  testWidgets('Close refusal is surfaced with the refusal text', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Close session'));
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.close_session');
    expect(frame, isNotNull);
    _replyOk(fake, frame!, <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'acknowledged': false,
      'refusal': 'agent is busy',
    });
    await tester.pump();
    await tester.pump();

    expect(
      find.textContaining('The agent refused to close session sess-9'),
      findsOneWidget,
    );
    expect(find.textContaining('agent is busy'), findsOneWidget);
  });

  testWidgets('Delete on Cancel does not call the daemon', (tester) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Delete session'));
    await tester.pump();
    await tester.pump();

    expect(find.text('Delete session?'), findsOneWidget);
    await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
    await tester.pump();
    await tester.pump();

    expect(_framesForAction(fake, 'acp.delete_session'), isEmpty);
  });

  testWidgets('Delete on confirm calls acp.delete_session', (tester) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Delete session'));
    await tester.pump();
    await tester.pump();

    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pump();
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.delete_session');
    expect(frame, isNotNull);
    expect(frame!['payload'], <String, dynamic>{'session_id': 'sess-9'});

    _replyOk(fake, frame, <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'acknowledged': true,
      'refusal': null,
    });
    await tester.pump();
    await tester.pump();

    expect(find.text('Deleted sess-9.'), findsOneWidget);
  });

  testWidgets('Delete refusal is surfaced with the refusal text', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Delete session'));
    await tester.pump();
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pump();
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.delete_session');
    expect(frame, isNotNull);
    _replyOk(fake, frame!, <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'acknowledged': false,
      'refusal': 'session is pinned',
    });
    await tester.pump();
    await tester.pump();

    expect(
      find.textContaining('The agent refused to delete session sess-9'),
      findsOneWidget,
    );
    expect(find.textContaining('session is pinned'), findsOneWidget);
  });

  testWidgets('Apply mode sends session and mode ids', (tester) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.enterText(find.byType(TextField).at(4), 'plan');
    await tester.tap(find.widgetWithText(FilledButton, 'Apply mode'));
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.set_mode');
    expect(frame, isNotNull);
    expect(frame!['payload'], <String, dynamic>{
      'session_id': 'sess-9',
      'mode_id': 'plan',
    });

    _replyOk(fake, frame, <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'modeId': 'plan',
    });
    await tester.pump();
    await tester.pump();

    expect(
      find.text('Set mode plan for session sess-9.'),
      findsOneWidget,
    );
  });

  testWidgets('Apply config sends a string value when boolean is off', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.enterText(find.byType(TextField).at(5), 'model');
    await tester.enterText(find.byType(TextField).at(6), 'gpt-x');
    await tester.tap(find.widgetWithText(FilledButton, 'Apply config'));
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.set_config_option');
    expect(frame, isNotNull);
    expect(frame!['payload'], <String, dynamic>{
      'session_id': 'sess-9',
      'config_id': 'model',
      'value': 'gpt-x',
    });

    _replyOk(fake, frame, <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'configId': 'model',
      'configOptions': <dynamic>[],
    });
    await tester.pump();
    await tester.pump();

    expect(
      find.text('Set config model for session sess-9.'),
      findsOneWidget,
    );
  });

  testWidgets('Apply config sends a boolean value when the switch is on', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.enterText(find.byType(TextField).at(5), 'telemetry');
    await tester.enterText(find.byType(TextField).at(6), 'TRUE');
    await tester.tap(find.byType(Switch));
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Apply config'));
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.set_config_option');
    expect(frame, isNotNull);
    expect(frame!['payload'], <String, dynamic>{
      'session_id': 'sess-9',
      'config_id': 'telemetry',
      'value': true,
    });

    _replyOk(fake, frame, <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'configId': 'telemetry',
      'configOptions': <dynamic>[],
    });
    await tester.pump();
    await tester.pump();

    expect(
      find.text('Set config telemetry for session sess-9.'),
      findsOneWidget,
    );
  });

  testWidgets('boolean config rejects a non-boolean value locally', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.enterText(find.byType(TextField).at(5), 'telemetry');
    await tester.enterText(find.byType(TextField).at(6), 'yes');
    await tester.tap(find.byType(Switch));
    await tester.pump();
    await tester.tap(find.widgetWithText(FilledButton, 'Apply config'));
    await tester.pump();

    expect(_framesForAction(fake, 'acp.set_config_option'), isEmpty);
    expect(
      find.text('Enter true or false for a boolean config value.'),
      findsOneWidget,
    );
  });

  testWidgets('empty session id blocks lifecycle actions locally', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await tester.tap(find.widgetWithText(FilledButton, 'Load session'));
    await tester.pump();

    expect(_framesForAction(fake, 'acp.load_session'), isEmpty);
    expect(find.text('Enter a session id first.'), findsOneWidget);
  });

  testWidgets('empty mode id blocks Apply mode locally', (tester) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Apply mode'));
    await tester.pump();

    expect(_framesForAction(fake, 'acp.set_mode'), isEmpty);
    expect(find.text('Enter a mode id first.'), findsOneWidget);
  });

  testWidgets('empty config id blocks Apply config locally', (tester) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.enterText(find.byType(TextField).at(6), 'gpt-x');
    await tester.tap(find.widgetWithText(FilledButton, 'Apply config'));
    await tester.pump();

    expect(_framesForAction(fake, 'acp.set_config_option'), isEmpty);
    expect(find.text('Enter a config id first.'), findsOneWidget);
  });

  testWidgets('empty string config value blocks Apply config locally', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.enterText(find.byType(TextField).at(5), 'model');
    await tester.tap(find.widgetWithText(FilledButton, 'Apply config'));
    await tester.pump();

    expect(_framesForAction(fake, 'acp.set_config_option'), isEmpty);
    expect(find.text('Enter a config value first.'), findsOneWidget);
  });

  testWidgets('Prompt session sends acp.prompt on the session id', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterPrompt(tester, 'hello session');
    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.prompt');
    expect(frame, isNotNull);
    expect(frame!['payload'], <String, dynamic>{
      'session_id': 'sess-9',
      'prompt': 'hello session',
      'permission_policy': 'prompt',
    });
    expect(_framesForAction(fake, 'acp.run'), isEmpty);

    _replyOk(fake, frame, <String, dynamic>{
      'sessionId': 'sess-9',
      'stopReason': 'end_turn',
      'finalText': 'session answer',
      'updateCount': 1,
    });
    await tester.pump();
    await tester.pump();

    expect(find.text('session answer'), findsOneWidget);
  });

  testWidgets('Prompt session error surfaces inline and re-enables', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterPrompt(tester, 'hello session');
    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.prompt');
    expect(frame, isNotNull);
    _replyError(fake, frame!, 'boom');
    await tester.pump();
    await tester.pump();

    expect(
      find.text('Connection failed. Check the daemon and retry.'),
      findsOneWidget,
    );
    expect(
      tester
          .widget<FilledButton>(
            find.widgetWithText(FilledButton, 'Prompt session'),
          )
          .onPressed,
      isNotNull,
    );
  });

  testWidgets('empty prompt blocks Prompt session locally', (tester) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
    await tester.pump();

    expect(_framesForAction(fake, 'acp.prompt'), isEmpty);
    expect(_framesForAction(fake, 'acp.run'), isEmpty);
    expect(find.text('Enter a prompt first.'), findsOneWidget);
  });

  testWidgets('empty session id blocks Prompt session locally', (tester) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterPrompt(tester, 'hello session');
    await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
    await tester.pump();

    expect(_framesForAction(fake, 'acp.prompt'), isEmpty);
    expect(_framesForAction(fake, 'acp.run'), isEmpty);
    expect(find.text('Enter a session id first.'), findsOneWidget);
  });

  testWidgets('Prompt session busy state blocks a duplicate call', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterPrompt(tester, 'hello session');
    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
    await tester.pump();

    expect(_framesForAction(fake, 'acp.prompt'), hasLength(1));
    expect(
      tester
          .widget<FilledButton>(
            find.widgetWithText(FilledButton, 'Prompt session'),
          )
          .onPressed,
      isNull,
    );

    await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
    await tester.pump();
    expect(_framesForAction(fake, 'acp.prompt'), hasLength(1));

    final frame = _lastFrameForAction(fake, 'acp.prompt');
    _replyOk(fake, frame!, <String, dynamic>{
      'sessionId': 'sess-9',
      'stopReason': 'end_turn',
      'finalText': 'done',
      'updateCount': 1,
    });
    await tester.pump();
    await tester.pump();
    expect(find.text('done'), findsOneWidget);
  });

  testWidgets('lifecycle RPC errors surface a user-safe message', (
    tester,
  ) async {
    final (client, fake) = await _widgetClient(tester);
    addTearDown(() => _disposeClient(tester, client));
    await _pumpScreen(tester, client, fake);

    await _enterSessionId(tester, 'sess-9');
    await tester.tap(find.widgetWithText(FilledButton, 'Close session'));
    await tester.pump();

    final frame = _lastFrameForAction(fake, 'acp.close_session');
    expect(frame, isNotNull);
    _replyError(fake, frame!, 'boom');
    await tester.pump();
    await tester.pump();

    expect(
      find.text('Connection failed. Check the daemon and retry.'),
      findsOneWidget,
    );
    expect(
      tester
          .widget<FilledButton>(
            find.widgetWithText(FilledButton, 'Load session'),
          )
          .onPressed,
      isNotNull,
    );
  });
}
