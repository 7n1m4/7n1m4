// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for McpConfigScreen wired to
// MockDaemonServer. Covers rendering configured servers & status/tools,
// adding/editing a server config, masked secret handling, refreshing status,
// and RPC error display.

import 'package:flutter_test/flutter_test.dart';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/modules/mcp_config_screen.dart';

import '../support/mock_daemon_server.dart';

Future<void> _tapVisible(WidgetTester tester, Finder finder) async {
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  await tester.tap(finder);
  await tester.pumpAndSettle();
}

Future<void> _enterVisibleText(
  WidgetTester tester,
  Finder finder,
  String text,
) async {
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  await tester.enterText(finder, text);
  await tester.pump();
}

void main() {
  late DaemonClient client;
  late MockDaemonServer server;

  setUp(() async {
    final connected = await createConnectedMockClient();
    client = connected.client;
    server = connected.server;
  });

  tearDown(() {
    client.dispose();
    server.dispose();
  });

  testWidgets(
    'renders configured servers, masked secrets, and enabled/disabled status',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1280, 2200);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      server.overrideHandler('mcp.config.get', (action, p) => {
            'filesystem': <String, dynamic>{
              'transport': 'stdio',
              'command': 'npx',
              'enabled': true,
              'hasToken': true,
              'env': <String, String>{'API_SECRET': '***'},
            },
            'httpbin': <String, dynamic>{
              'transport': 'http',
              'url': 'https://mcp.example.invalid/httpbin',
              'enabled': false,
              'hasToken': false,
            },
          });
      server.overrideHandler('mcp.status', (action, p) => <String, dynamic>{
            'servers': <String>['filesystem'],
          });

      await tester.pumpWidget(
        MaterialApp(home: McpConfigScreen(client: client)),
      );
      await tester.pumpAndSettle();

      expect(find.text('MCP Servers'), findsOneWidget);
      expect(find.text('filesystem'), findsOneWidget);
      expect(find.text('httpbin'), findsOneWidget);
      expect(find.text('enabled'), findsOneWidget);
      expect(find.text('disabled'), findsOneWidget);
      expect(find.text('stdio · npx'), findsOneWidget);
      expect(
        find.text('http · https://mcp.example.invalid/httpbin'),
        findsOneWidget,
      );
      expect(find.text('Config (secrets masked)'), findsNWidgets(2));
      expect(find.text('hasToken: true'), findsOneWidget);
      expect(find.text('hasToken: false'), findsOneWidget);
      // Raw secret values never reach the widget tree.
      expect(find.textContaining('sk-live-mcp-secret'), findsNothing);
      expect(find.textContaining('env-secret-value'), findsNothing);
    },
  );

  testWidgets(
    'refreshes status and registry via Reload and Search buttons',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1280, 2200);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      server.overrideHandler('mcp.config.get', (action, p) => <String, dynamic>{});
      server.overrideHandler('mcp.status', (action, p) => <String, dynamic>{
            'servers': <String>[],
          });
      server.overrideHandler('mcp.list_servers', (action, p) => <String, dynamic>{
            'servers': <Map<String, dynamic>>[
              <String, dynamic>{
                'name': 'filesystem',
                'description': 'Mock MCP filesystem server',
                'url': 'https://mcp.example.invalid/filesystem',
                'version': '1.0.0',
              },
            ],
          });

      await tester.pumpWidget(
        MaterialApp(home: McpConfigScreen(client: client)),
      );
      await tester.pumpAndSettle();

      expect(find.text('No MCP server is configured on the daemon.'), findsOneWidget);
      expect(find.textContaining('Mock MCP filesystem server'), findsNothing);

      // Reload refreshes mcp.config.get / mcp.status.
      await _tapVisible(
        tester,
        find.widgetWithText(FloatingActionButton, 'Reload'),
      );
      expect(
        server.recordedCalls.any((c) => c.action == 'mcp.config.get'),
        isTrue,
      );

      // Search refreshes the registry via mcp.list_servers.
      await _tapVisible(tester, find.widgetWithText(TextButton, 'Search'));
      expect(find.textContaining('Mock MCP filesystem server'), findsOneWidget);
      expect(
        server.recordedCalls.any((c) => c.action == 'mcp.list_servers'),
        isTrue,
      );
    },
  );

  testWidgets(
    'adds a new server config through mcp.config.set and reloads',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1280, 2200);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      final mcpServers = <String, Map<String, dynamic>>{};

      server.overrideHandler('mcp.config.get', (action, p) => <String, dynamic>{
            for (final entry in mcpServers.entries)
              entry.key: <String, dynamic>{
                ...entry.value,
                if (entry.value.containsKey('token'))
                  'hasToken': (entry.value['token'] ?? '').toString().isNotEmpty
                else
                  'hasToken': false,
                if (entry.value['env'] is Map)
                  'env': <String, String>{
                    for (final k in (entry.value['env'] as Map).keys)
                      k.toString(): '***',
                  },
              },
          });
      server.overrideHandler('mcp.status', (action, p) => <String, dynamic>{
            'servers': mcpServers.entries
                .where((e) => e.value['enabled'] != false)
                .map((e) => e.key)
                .toList(growable: false),
          });
      server.overrideHandler('mcp.config.set', (action, p) {
        for (final entry in p.entries) {
          if (entry.value is Map<String, dynamic>) {
            mcpServers[entry.key] = <String, dynamic>{
              ...?mcpServers[entry.key],
              ...(entry.value as Map<String, dynamic>),
            };
          }
        }
        return <String, dynamic>{'ok': true};
      });

      await tester.pumpWidget(
        MaterialApp(home: McpConfigScreen(client: client)),
      );
      await tester.pumpAndSettle();

      expect(find.text('No MCP server is configured on the daemon.'), findsOneWidget);

      await _tapVisible(tester, find.widgetWithText(TextButton, 'Add server'));

      await _enterVisibleText(
        tester,
        find.widgetWithText(TextField, 'Server name'),
        'new-server',
      );
      await _tapVisible(
        tester,
        find.widgetWithText(ChoiceChip, 'http'),
      );
      await _enterVisibleText(
        tester,
        find.widgetWithText(TextField, 'URL'),
        'https://mcp.example.invalid/new-server',
      );
      await tester.tap(find.widgetWithText(FilledButton, 'Add'));
      await tester.pumpAndSettle();

      expect(
        server.recordedCalls.any(
          (c) =>
              c.action == 'mcp.config.set' &&
              pContainsServer(c.payload, 'new-server'),
        ),
        isTrue,
      );
      expect(find.text('new-server'), findsOneWidget);
    },
  );

  testWidgets(
    'edits a server config and writes back through mcp.config.set',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1280, 2200);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      server.overrideHandler('mcp.config.get', (action, p) => {
            'filesystem': <String, dynamic>{
              'transport': 'stdio',
              'command': 'npx',
              'enabled': true,
              'hasToken': true,
            },
          });
      server.overrideHandler('mcp.status', (action, p) => <String, dynamic>{
            'servers': <String>['filesystem'],
          });
      server.overrideHandler('mcp.config.set', (action, p) {
        expect(p.containsKey('filesystem'), isTrue);
        return <String, dynamic>{'ok': true};
      });

      await tester.pumpWidget(
        MaterialApp(home: McpConfigScreen(client: client)),
      );
      await tester.pumpAndSettle();

      await _tapVisible(
        tester,
        find.widgetWithText(FilledButton, 'Edit'),
      );
      await tester.pumpAndSettle();

      // Edit the command field (first sorted key) and save.
      final commandField = find.descendant(
        of: find.byType(AlertDialog).last,
        matching: find.byType(TextField).at(0),
      );
      await _enterVisibleText(tester, commandField, 'npmx');
      await tester.tap(find.widgetWithText(FilledButton, 'Save'));
      await tester.pumpAndSettle();

      expect(
        server.recordedCalls.any(
          (c) =>
              c.action == 'mcp.config.set' &&
              (c.payload['filesystem'] as Map?)?['command'] == 'npmx',
        ),
        isTrue,
      );
    },
  );

  testWidgets(
    'verifies masked secret handling: raw secret never rendered, blank token keeps it',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1280, 2200);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      server.overrideHandler('mcp.config.get', (action, p) => {
            'filesystem': <String, dynamic>{
              'transport': 'stdio',
              'command': 'npx',
              'enabled': true,
              'hasToken': true,
              'env': <String, dynamic>{'API_SECRET': '***'},
            },
          });
      server.overrideHandler('mcp.status', (action, p) => <String, dynamic>{
            'servers': <String>['filesystem'],
          });
      server.overrideHandler('mcp.config.set', (action, p) {
        final fs = p['filesystem'];
        expect(fs, isNotNull);
        // Masked config carries no raw 'token' key (write-only secret).
        expect(fs.containsKey('token'), isFalse);
        return <String, dynamic>{'ok': true};
      });

      await tester.pumpWidget(
        MaterialApp(home: McpConfigScreen(client: client)),
      );
      await tester.pumpAndSettle();

      expect(find.text('filesystem'), findsOneWidget);
      expect(find.text('hasToken: true'), findsOneWidget);
      expect(find.textContaining('***'), findsOneWidget);
      expect(find.textContaining('sk-live-mcp-secret-999'), findsNothing);
      expect(find.textContaining('env-secret-value-42'), findsNothing);

      // Edit and save without changes -> config.set called with no token key
      // (write-only secret is not rotated by a blank field).
      await _tapVisible(
        tester,
        find.widgetWithText(FilledButton, 'Edit'),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, 'Save'));
      await tester.pumpAndSettle();

      expect(
        server.recordedCalls.any(
          (c) => c.action == 'mcp.config.set' &&
              (c.payload['filesystem'] as Map?)?.containsKey('token') == false,
        ),
        isTrue,
      );
    },
  );

  testWidgets(
    'opens the Tools dialog and lists tools via mcp.tools_list',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1280, 2200);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      server.overrideHandler('mcp.config.get', (action, p) => {
            'filesystem': <String, dynamic>{
              'transport': 'stdio',
              'command': 'npx',
              'enabled': true,
            },
          });
      server.overrideHandler('mcp.status', (action, p) => <String, dynamic>{
            'servers': <String>['filesystem'],
          });
      server.overrideHandler('mcp.tools_list', (action, p) => <String, dynamic>{
            'tools': <Map<String, dynamic>>[
              <String, dynamic>{
                'name': 'read_file',
                'description': 'Read a file from disk',
                'inputSchema': <String, dynamic>{'type': 'object'},
              },
            ],
          });

      await tester.pumpWidget(
        MaterialApp(home: McpConfigScreen(client: client)),
      );
      await tester.pumpAndSettle();

      await _tapVisible(tester, find.widgetWithText(FilledButton, 'Tools'));
      expect(find.text('filesystem tools'), findsOneWidget);
      expect(find.text('read_file'), findsOneWidget);
      expect(find.text('Read a file from disk'), findsOneWidget);
      expect(
        server.recordedCalls.any((c) => c.action == 'mcp.tools_list'),
        isTrue,
      );
    },
  );

  testWidgets(
    'displays RPC error when mcp.config.get fails',
    (WidgetTester tester) async {
      tester.view.physicalSize = const Size(1280, 2200);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(tester.view.reset);

      server.failNext('mcp.config.get', 'rpc_handler_error', 'config unavailable');

      await tester.pumpWidget(
        MaterialApp(home: McpConfigScreen(client: client)),
      );
      await tester.pumpAndSettle();

      expect(find.textContaining('Connection failed'), findsOneWidget);
    },
  );
}

bool pContainsServer(Map<String, dynamic> p, String name) {
  final v = p[name];
  return v is Map<String, dynamic>;
}
