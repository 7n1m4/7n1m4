// SPDX-License-Identifier: MIT

// TDD coverage for mcp_config_screen.dart branches not exercised by
// mcp_config_edit_test.dart: the empty-config notice (including a non-Map
// server entry), `_load` String-error branches for `mcp.config.get` /
// `mcp.status` via `userSafeConnectionError`, registry loading/success/error
// (`_loadRegistry`, `_RegistryServer.fromJson`), and the tools dialog
// (`_showTools`, `_McpToolsDialog` args/env getters in their List/Map and
// fallback shapes, test, and tool-call paths). Driven through a recording
// FakeChatClient double behind the real DaemonClient MCP verbs.

import 'dart:async';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/modules/mcp_config_screen.dart';

import '../support/fakes.dart';

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);

/// Recording double: answers the two load verbs from fields, the MCP dialog
/// verbs from reply fields, and lets a test inject a throw (`failures`) or a
/// custom reply (`handlers`) per action.
class _McpFake extends FakeChatClient {
  _McpFake({this.configData = const {}, this.enabledServers = const []});

  Map<String, dynamic> configData;
  List<String> enabledServers;

  List<Map<String, dynamic>> registryReply = <Map<String, dynamic>>[];
  List<Map<String, dynamic>> toolsReply = <Map<String, dynamic>>[
    <String, dynamic>{'name': 'read_file', 'description': 'Read a file'},
  ];
  int toolCountReply = 1;
  Map<String, dynamic> toolCallReply = <String, dynamic>{
    'text': 'ok',
    'content': <dynamic>[],
    'isError': false,
  };

  final List<(String, Map<String, dynamic>?)> calls =
      <(String, Map<String, dynamic>?)>[];
  final Map<String, Object> failures = <String, Object>{};
  final Map<String, FutureOr<RpcReply> Function(Map<String, dynamic>? payload)>
      handlers =
      <String, FutureOr<RpcReply> Function(Map<String, dynamic>?)>{};

  List<(String, Map<String, dynamic>?)> callsFor(String action) =>
      calls.where((c) => c.$1 == action).toList();

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action, payload));
    final failure = failures[action];
    if (failure != null) throw failure;
    final handler = handlers[action];
    if (handler != null) return await handler(payload);
    if (action == 'mcp.config.get') return _ok(action, configData);
    if (action == 'mcp.status') {
      return _ok(action, <String, dynamic>{'servers': enabledServers});
    }
    if (action == 'mcp.list_servers') {
      return _ok(action, <String, dynamic>{'servers': registryReply});
    }
    if (action == 'mcp.tools_list') {
      return _ok(action, <String, dynamic>{'tools': toolsReply});
    }
    if (action == 'mcp.test') {
      return _ok(action, <String, dynamic>{'toolCount': toolCountReply});
    }
    if (action == 'mcp.tools_call') return _ok(action, toolCallReply);
    throw StateError('unexpected $action');
  }
}

Future<void> _pumpScreen(WidgetTester tester, _McpFake client) async {
  tester.view.physicalSize = const Size(800, 2600);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  addTearDown(client.dispose);
  await tester.pumpWidget(
    MaterialApp(home: McpConfigScreen(client: client)),
  );
  await tester.pumpAndSettle();
}

Future<void> _openTools(WidgetTester tester) async {
  for (var i = 0; i < 30; i++) {
    final tools = find.widgetWithText(FilledButton, 'Tools').first;
    await tester.tap(tools);
    await tester.pumpAndSettle();
    if (find.textContaining(' tools').evaluate().isNotEmpty ||
        find.byIcon(Icons.play_arrow).evaluate().isNotEmpty) {
      return;
    }
    await tester.pump();
  }
  fail('tools dialog did not open');
}


Future<void> _tapSearch(WidgetTester tester) async {
  final search = find.widgetWithText(TextButton, 'Search');
  await tester.ensureVisible(search);
  await tester.tap(search);
  await tester.pumpAndSettle();
}

_McpFake _filesystemFake() {
  return _McpFake(
    configData: <String, dynamic>{
      'filesystem': <String, dynamic>{
        'transport': 'stdio',
        'command': 'npx',
        'args': <String>['-y'],
        'env': <String, dynamic>{'A': '1'},
      },
    },
    enabledServers: const <String>['filesystem'],
  );
}



Future<void> _confirmCallDialog(WidgetTester tester) async {
  await tester.tap(find.widgetWithText(FilledButton, 'Call'));
  await tester.pumpAndSettle();
}

Future<void> _openCallDialog(WidgetTester tester, _McpFake client) async {
  await _pumpScreen(tester, client);
  await _openTools(tester);
  final play = find.byIcon(Icons.play_arrow);
  for (var i = 0; i < 20 && play.evaluate().isEmpty; i++) {
    await tester.pump();
  }
  await tester.tap(play.first);
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('empty config shows the no-server notice and no actions', (
    tester,
  ) async {
    final client = _McpFake();
    await _pumpScreen(tester, client);

    expect(
      find.text('No MCP server is configured on the daemon.'),
      findsOneWidget,
    );
    expect(find.widgetWithText(FilledButton, 'Edit'), findsNothing);
    expect(find.widgetWithText(FilledButton, 'Tools'), findsNothing);
    expect(find.text('Registry'), findsOneWidget);
  });

  testWidgets('config.get failure shows the safe error and keeps the notice', (
    tester,
  ) async {
    final client = _McpFake();
    client.failures['mcp.config.get'] = const DaemonClientException(
      kind: DaemonFailureKind.timeout,
      message: 'slow token=supersecret',
    );
    await _pumpScreen(tester, client);

    expect(
      find.text('The daemon did not respond in time. Please retry.'),
      findsOneWidget,
    );
    expect(
      find.text('No MCP server is configured on the daemon.'),
      findsOneWidget,
    );
    expect(find.textContaining('supersecret'), findsNothing);
  });

  testWidgets('status failure shows its safe error and a disabled server', (
    tester,
  ) async {
    final client = _filesystemFake();
    client.failures['mcp.status'] = const DaemonClientException(
      kind: DaemonFailureKind.notConnected,
      message: 'down',
    );
    await _pumpScreen(tester, client);

    expect(find.text('Not connected to the daemon.'), findsOneWidget);
    expect(find.text('filesystem'), findsOneWidget);
    expect(find.text('disabled'), findsOneWidget);
    expect(find.text('stdio · npx'), findsOneWidget);
  });

  testWidgets('config error wins when both load verbs fail', (tester) async {
    final client = _McpFake();
    client.failures['mcp.config.get'] = const DaemonClientException(
      kind: DaemonFailureKind.timeout,
      message: 'slow',
    );
    client.failures['mcp.status'] = const DaemonClientException(
      kind: DaemonFailureKind.rpc,
      message: 'rejected',
      code: 'auth_rejected',
    );
    await _pumpScreen(tester, client);

    expect(
      find.text('The daemon did not respond in time. Please retry.'),
      findsOneWidget,
    );
    expect(
      find.textContaining('rejected the connection'),
      findsNothing,
    );
  });

  testWidgets('url server card renders transport target and entry values', (
    tester,
  ) async {
    final client = _McpFake(
      configData: <String, dynamic>{
        'remote': <String, dynamic>{
          'transport': 'http',
          'url': 'https://mcp.example.invalid',
          'note': '',
          'missing': null,
        },
      },
      enabledServers: const <String>['remote'],
    );
    await _pumpScreen(tester, client);

    expect(find.text('http · https://mcp.example.invalid'), findsOneWidget);
    expect(find.text('enabled'), findsOneWidget);
    expect(find.text('note: (empty)'), findsOneWidget);
    expect(find.text('missing: null'), findsOneWidget);
  });

  testWidgets('non-Map server value renders defaults and empty tools', (
    tester,
  ) async {
    final client = _McpFake(
      configData: <String, dynamic>{'bare': 'oops'},
    )..toolsReply = <Map<String, dynamic>>[];
    await _pumpScreen(tester, client);

    expect(find.text('bare'), findsOneWidget);
    expect(find.text('stdio · not configured'), findsOneWidget);
    expect(find.text('disabled'), findsOneWidget);

    await _openTools(tester);
    expect(find.text('bare tools'), findsOneWidget);
    expect(find.text('This server exposes no tools.'), findsOneWidget);
    final payload = client.callsFor('mcp.tools_list').single.$2;
    expect(payload, isEmpty);
  });

  testWidgets('registry search renders entries, tolerating missing fields', (
    tester,
  ) async {
    final client = _McpFake()
      ..registryReply = <Map<String, dynamic>>[
        <String, dynamic>{
          'name': 'alpha-reg',
          'description': 'Alpha registry server',
          'url': 'https://example.invalid/alpha',
        },
        <String, dynamic>{'name': 'gamma'},
        <String, dynamic>{'name': 7, 'description': null, 'url': null},
      ];
    await _pumpScreen(tester, client);

    await _tapSearch(tester);

    expect(find.text('alpha-reg'), findsOneWidget);
    expect(
      find.text('Alpha registry server\nhttps://example.invalid/alpha'),
      findsOneWidget,
    );
    // Missing description/url fall back to empty strings in fromJson.
    expect(find.text('gamma'), findsOneWidget);
    expect(find.text('7'), findsOneWidget);
    final payload = client.callsFor('mcp.list_servers').single.$2;
    expect(payload, <String, dynamic>{'limit': 50});
  });

  testWidgets('registry failure shows a safe error without the raw message', (
    tester,
  ) async {
    final client = _McpFake();
    client.failures['mcp.list_servers'] = StateError('boom token=abc123');
    await _pumpScreen(tester, client);

    await _tapSearch(tester);

    expect(
      find.text('Connection failed. Check the daemon and retry.'),
      findsOneWidget,
    );
    expect(find.textContaining('boom'), findsNothing);
    expect(find.textContaining('abc123'), findsNothing);
  });

  testWidgets('registry search disables itself while loading', (tester) async {
    final client = _McpFake();
    final gate = Completer<RpcReply>();
    client.handlers['mcp.list_servers'] = (_) => gate.future;
    await _pumpScreen(tester, client);

    final search = find.widgetWithText(TextButton, 'Search');
    await tester.ensureVisible(search);
    await tester.tap(search);
    await tester.pump();

    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(
      tester.widget<TextButton>(search).onPressed,
      isNull,
    );

    client.registryReply = <Map<String, dynamic>>[
      <String, dynamic>{'name': 'late-reg', 'url': 'https://example.invalid'},
    ];
    gate.complete(
      _ok('mcp.list_servers', <String, dynamic>{
        'servers': client.registryReply,
      }),
    );
    await tester.pumpAndSettle();

    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(find.text('late-reg'), findsOneWidget);
  });

  testWidgets('tools dialog forwards filtered args and mapped env', (
    tester,
  ) async {
    final client = _McpFake(
      configData: <String, dynamic>{
        'filesystem': <String, dynamic>{
          'transport': 'stdio',
          'command': 'npx',
          'args': <dynamic>['-y', 42, 'srv'],
          'env': <String, dynamic>{'MASKED': null, 'RETRIES': 3},
        },
      },
      enabledServers: const <String>['filesystem'],
    );
    await _pumpScreen(tester, client);

    await _openTools(tester);

    expect(find.text('filesystem tools'), findsOneWidget);
    expect(find.text('read_file'), findsOneWidget);
    expect(find.text('Read a file'), findsOneWidget);
    final payload = client.callsFor('mcp.tools_list').single.$2!;
    expect(payload['command'], 'npx');
    expect(payload['transport'], 'stdio');
    expect(payload['args'], <String>['-y', 'srv']);
    expect(payload['env'], <String, String>{'MASKED': '', 'RETRIES': '3'});
    expect(payload.containsKey('url'), isFalse);

    await tester.tap(find.widgetWithText(FilledButton, 'Close'));
    await tester.pumpAndSettle();
    expect(find.byType(AlertDialog), findsNothing);
    expect(find.text('filesystem tools'), findsNothing);
  });

  testWidgets('tools dialog falls back when args/env are not collections', (
    tester,
  ) async {
    final client = _McpFake(
      configData: <String, dynamic>{
        'web': <String, dynamic>{
          'transport': 'http',
          'url': 'https://x.invalid',
          'args': 'notalist',
          'env': 'notamap',
        },
      },
      enabledServers: const <String>['web'],
    )..toolsReply = <Map<String, dynamic>>[
      <String, dynamic>{'name': 'search', 'description': 'Search the web'},
    ];
    await _pumpScreen(tester, client);

    await _openTools(tester);

    expect(find.text('search'), findsOneWidget);
    final payload = client.callsFor('mcp.tools_list').single.$2!;
    expect(payload['url'], 'https://x.invalid');
    expect(payload['transport'], 'http');
    expect(payload.containsKey('command'), isFalse);
    expect(payload.containsKey('args'), isFalse);
    expect(payload.containsKey('env'), isFalse);
  });

  testWidgets('tools dialog load failure shows the safe RPC error', (
    tester,
  ) async {
    final client = _filesystemFake();
    client.handlers['mcp.tools_list'] =
        (_) => const RpcReply(
          action: 'mcp.tools_list',
          ok: false,
          error: RpcError(
            code: 'rpc_unknown_method',
            message: 'missing token=zzz',
          ),
        );
    await _pumpScreen(tester, client);

    await _openTools(tester);

    expect(
      find.text('The daemon could not complete the request.'),
      findsOneWidget,
    );
    expect(find.textContaining('zzz'), findsNothing);
  });

  testWidgets('tools Test reports the tool count on success', (tester) async {
    final client = _filesystemFake()..toolCountReply = 3;
    await _pumpScreen(tester, client);
    await _openTools(tester);

    await tester.tap(find.widgetWithText(OutlinedButton, 'Test'));
    await tester.pumpAndSettle();

    expect(find.text('OK · 3 tool(s)'), findsOneWidget);
    final payload = client.callsFor('mcp.test').single.$2!;
    expect(payload['command'], 'npx');
    expect(payload['args'], <String>['-y']);
    expect(payload['env'], <String, String>{'A': '1'});
  });

  testWidgets('tools Test failure shows the safe timeout error', (
    tester,
  ) async {
    final client = _filesystemFake();
    client.failures['mcp.test'] = const DaemonClientException(
      kind: DaemonFailureKind.timeout,
      message: 'slow',
    );
    await _pumpScreen(tester, client);
    await _openTools(tester);

    await tester.tap(find.widgetWithText(OutlinedButton, 'Test'));
    await tester.pumpAndSettle();

    expect(
      find.text('The daemon did not respond in time. Please retry.'),
      findsOneWidget,
    );
  });

  testWidgets('calling a tool sends JSON arguments and renders Result status', (
    tester,
  ) async {
    final client = _filesystemFake()
      ..toolsReply = <Map<String, dynamic>>[
        <String, dynamic>{'name': 'write_file', 'description': 'Write'},
      ]
      ..toolCallReply = <String, dynamic>{
        'text': 'wrote /x',
        'content': <dynamic>[],
        'isError': false,
      };
    await _openCallDialog(tester, client);

    expect(find.text('Call write_file'), findsOneWidget);
    await tester.enterText(
      find.widgetWithText(TextField, 'Arguments (JSON object)'),
      '{"path":"/x"}',
    );
    await _confirmCallDialog(tester);

    final payload = client.callsFor('mcp.tools_call').single.$2!;
    expect(payload['tool'], 'write_file');
    expect(payload['arguments'], <String, dynamic>{'path': '/x'});
    expect(payload['command'], 'npx');
    expect(payload['args'], <String>['-y']);
    expect(payload['env'], <String, String>{'A': '1'});
    expect(find.text('Result: wrote /x'), findsOneWidget);
  });

  testWidgets('cancelling the tool call dialog settles cleanly and sends nothing', (
    tester,
  ) async {
    final client = _filesystemFake()
      ..toolsReply = <Map<String, dynamic>>[
        <String, dynamic>{'name': 'write_file', 'description': 'Write'},
      ];
    await _openCallDialog(tester, client);

    await tester.enterText(
      find.widgetWithText(TextField, 'Arguments (JSON object)'),
      '{"path":"/x"}',
    );
    await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
    await tester.pumpAndSettle();

    expect(client.callsFor('mcp.tools_call'), isEmpty);
    expect(find.text('Call write_file'), findsNothing);
    expect(find.text('filesystem tools'), findsOneWidget);
  });

  testWidgets('calling a tool with non-object JSON sends nothing and shows error', (
    tester,
  ) async {
    final client = _filesystemFake()
      ..toolsReply = <Map<String, dynamic>>[
        <String, dynamic>{'name': 'write_file', 'description': 'Write'},
      ];
    await _openCallDialog(tester, client);

    await tester.enterText(
      find.widgetWithText(TextField, 'Arguments (JSON object)'),
      '[]',
    );
    await _confirmCallDialog(tester);

    expect(client.callsFor('mcp.tools_call'), isEmpty);
    expect(find.text('arguments must be a JSON object'), findsOneWidget);
  });

  testWidgets('calling a nameless tool opens nothing and sends nothing', (
    tester,
  ) async {
    final client = _filesystemFake()
      ..toolsReply = <Map<String, dynamic>>[
        <String, dynamic>{'name': '', 'description': 'nameless'},
      ];
    await _pumpScreen(tester, client);
    await _openTools(tester);

    await tester.tap(find.byIcon(Icons.play_arrow).first);
    await tester.pumpAndSettle();

    expect(find.textContaining('Call '), findsNothing);
    expect(client.callsFor('mcp.tools_call'), isEmpty);
    expect(find.text('filesystem tools'), findsOneWidget);
  });

  testWidgets('tool error result renders Error status and sends parsed arguments', (
    tester,
  ) async {
    final client = _filesystemFake()
      ..toolsReply = <Map<String, dynamic>>[
        <String, dynamic>{'name': 'write_file', 'description': 'Write'},
      ]
      ..toolCallReply = <String, dynamic>{
        'text': '',
        'content': <Map<String, dynamic>>[
          <String, dynamic>{},
          <String, dynamic>{},
        ],
        'isError': true,
      };
    await _openCallDialog(tester, client);

    await tester.enterText(
      find.widgetWithText(TextField, 'Arguments (JSON object)'),
      '{}',
    );
    await _confirmCallDialog(tester);

    expect(client.callsFor('mcp.tools_call').single.$2!['arguments'],
        <String, dynamic>{});
    expect(find.text('Error: 2 content item(s)'), findsOneWidget);
  });

  testWidgets('tool call RPC failure shows safe error and leaks no secret', (
    tester,
  ) async {
    final client = _filesystemFake()
      ..toolsReply = <Map<String, dynamic>>[
        <String, dynamic>{'name': 'write_file', 'description': 'Write'},
      ];
    client.handlers['mcp.tools_call'] =
        (_) => const RpcReply(
          action: 'mcp.tools_call',
          ok: false,
          error: RpcError(
            code: 'invalid_token',
            message: 'bad token=zzz',
          ),
        );
    await _openCallDialog(tester, client);

    await tester.enterText(
      find.widgetWithText(TextField, 'Arguments (JSON object)'),
      '{}',
    );
    await _confirmCallDialog(tester);

    expect(client.callsFor('mcp.tools_call'), hasLength(1));
    expect(
      find.text('The daemon rejected the connection. Check the auth token.'),
      findsOneWidget,
    );
    expect(find.textContaining('zzz'), findsNothing);
  });
}
