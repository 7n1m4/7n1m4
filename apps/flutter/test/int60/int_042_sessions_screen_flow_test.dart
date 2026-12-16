// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for [SessionsScreen] wired directly to
// [MockDaemonServer] through a real [DaemonClient]. Covers listing, creating,
// activating/switching, forking/deleting sessions, plus empty and RPC-error
// states. Mirrors the conventions used by
// test/e2e/e2e_memory_sessions_vault_test.dart.

import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/data/daemon_vault_ports.dart';
import 'package:anima_control/features/sessions/sessions_screen.dart';

import '../support/mock_daemon_server.dart';

class _FakeVaultFilePorts implements VaultFilePorts {
  @override
  Future<PlatformFile?> pickJsonl() async => null;

  @override
  Future<Uri?> saveJsonl(String fileName, Uint8List bytes) async =>
      Uri.file('/tmp/$fileName');

  @override
  Future<PlatformFile?> pickZip() async => null;

  @override
  Future<Uri?> saveZip(String fileName, Uint8List bytes) async => null;
}

Future<void> _tapVisible(WidgetTester tester, Finder finder) async {
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  await tester.tap(finder);
  await tester.pumpAndSettle();
}

Future<void> _seedSession(DaemonClient client, {String? title}) async {
  await client.sessionsCreate(title: title);
}

void main() {
  late DaemonClient client;
  late MockDaemonServer server;
  late VaultFilePorts previousPorts;

  setUp(() async {
    previousPorts = vaultFilePorts;
    vaultFilePorts = _FakeVaultFilePorts();
    final connected = await createConnectedMockClient();
    client = connected.client;
    server = connected.server;
  });

  tearDown(() {
    vaultFilePorts = previousPorts;
    client.dispose();
    server.dispose();
  });

  testWidgets('renders empty state when no sessions exist', (
    WidgetTester tester,
  ) async {
    tester.view.physicalSize = const Size(1280, 2200);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    await tester.pumpWidget(MaterialApp(home: SessionsScreen(client: client)));
    await tester.pumpAndSettle();

    expect(find.text('Sessions').first, findsOneWidget);
    expect(find.text('No sessions'), findsOneWidget);
    expect(
      find.byKey(const Key('sessions-filter')),
      findsOneWidget,
    );
    expect(
      server.recordedCalls.any((c) => c.action == 'sessions.list'),
      isTrue,
    );
  });

  testWidgets('lists seeded sessions and core/vault counts', (
    WidgetTester tester,
  ) async {
    tester.view.physicalSize = const Size(1280, 2200);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    await _seedSession(client, title: 'Alpha Session');
    await _seedSession(client, title: 'Beta Session');

    await tester.pumpWidget(MaterialApp(home: SessionsScreen(client: client)));
    await tester.pumpAndSettle();

    expect(find.text('Alpha Session'), findsOneWidget);
    expect(find.text('Beta Session'), findsOneWidget);
    expect(find.text('Session count (core)'), findsOneWidget);
    expect(find.text('Message count (core)'), findsOneWidget);
    expect(find.text('Chat sessions (vault)'), findsOneWidget);
    expect(
      server.recordedCalls.any((c) => c.action == 'sessions.list'),
      isTrue,
    );
  });

  testWidgets('creating a new session lists it via sessions.create', (
    WidgetTester tester,
  ) async {
    tester.view.physicalSize = const Size(1280, 2200);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final created = await client.sessionsCreate(title: 'Brand New Session');
    final sessionId = created.sessionId;

    await tester.pumpWidget(MaterialApp(home: SessionsScreen(client: client)));
    await tester.pumpAndSettle();

    expect(find.text('Brand New Session'), findsOneWidget);
    expect(
      server.recordedCalls.any((c) => c.action == 'sessions.create'),
      isTrue,
    );
    expect(sessionId, isNotEmpty);
  });

  testWidgets('activating a session records sessions.activate and shows status', (
    WidgetTester tester,
  ) async {
    tester.view.physicalSize = const Size(1280, 2200);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final created = await client.sessionsCreate(title: 'To activate');
    final sessionId = created.sessionId;

    await tester.pumpWidget(MaterialApp(home: SessionsScreen(client: client)));
    await tester.pumpAndSettle();

    await _tapVisible(
      tester,
      find.descendant(
        of: find.widgetWithText(ListTile, 'To activate'),
        matching: find.byIcon(Icons.play_arrow),
      ),
    );

    expect(find.textContaining('Activated session $sessionId'), findsOneWidget);
    expect(
      server.recordedCalls.any(
        (c) =>
            c.action == 'sessions.activate' &&
            c.payload['session_id'] == sessionId,
      ),
      isTrue,
    );
  });

  testWidgets('forking a session adds a fork row and records sessions.fork', (
    WidgetTester tester,
  ) async {
    tester.view.physicalSize = const Size(1280, 2200);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final created = await client.sessionsCreate(title: 'To fork');
    final sessionId = created.sessionId;

    await tester.pumpWidget(MaterialApp(home: SessionsScreen(client: client)));
    await tester.pumpAndSettle();

    await _tapVisible(
      tester,
      find.descendant(
        of: find.widgetWithText(ListTile, 'To fork'),
        matching: find.byIcon(Icons.call_split),
      ),
    );

    expect(find.textContaining('Forked session $sessionId into '), findsOneWidget);
    expect(find.text('To fork (fork)'), findsOneWidget);
    expect(
      server.recordedCalls.any(
        (c) =>
            c.action == 'sessions.fork' &&
            c.payload['session_id'] == sessionId,
      ),
      isTrue,
    );
    final all = await client.sessionsList();
    expect(all.any((s) => s['title'] == 'To fork (fork)'), isTrue);
  });

  testWidgets('deleting a session confirms and removes it from UI and daemon', (
    WidgetTester tester,
  ) async {
    tester.view.physicalSize = const Size(1280, 2200);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final created = await client.sessionsCreate(title: 'To delete');
    final sessionId = created.sessionId;

    await tester.pumpWidget(MaterialApp(home: SessionsScreen(client: client)));
    await tester.pumpAndSettle();

    await _tapVisible(
      tester,
      find.descendant(
        of: find.widgetWithText(ListTile, 'To delete'),
        matching: find.byIcon(Icons.delete),
      ),
    );

    expect(find.text('Delete session?'), findsOneWidget);
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();

    expect(find.textContaining('Deleted session $sessionId'), findsOneWidget);
    expect(find.text('To delete'), findsNothing);
    final remaining = await client.sessionsList();
    expect(remaining.any((s) => s['id'] == sessionId), isFalse);
  });

  testWidgets('surfaces an RPC error when sessions.list fails', (
    WidgetTester tester,
  ) async {
    tester.view.physicalSize = const Size(1280, 2200);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    server.failNext('sessions.list', 'rpc_handler_error', 'store unavailable');

    await tester.pumpWidget(MaterialApp(home: SessionsScreen(client: client)));
    await tester.pumpAndSettle();

    expect(find.text('store unavailable'), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsNothing);
  });

  testWidgets('exporting a session writes JSONL through vault file ports', (
    WidgetTester tester,
  ) async {
    tester.view.physicalSize = const Size(1280, 2200);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    final created = await client.sessionsCreate(title: 'To export');
    final sessionId = created.sessionId;
    await client.call(
      'chat.send',
      payload: <String, dynamic>{
        'sessionId': sessionId,
        'content': 'Exportable turn',
      },
    );

    await tester.pumpWidget(MaterialApp(home: SessionsScreen(client: client)));
    await tester.pumpAndSettle();

    await _tapVisible(
      tester,
      find.descendant(
        of: find.widgetWithText(ListTile, 'To export'),
        matching: find.byIcon(Icons.download),
      ),
    );

    expect(
      find.textContaining('Exported session $sessionId to /tmp/'),
      findsOneWidget,
    );
    expect(
      server.recordedCalls.any(
        (c) => c.action == 'sessions.export' &&
            c.payload['session_id'] == sessionId,
      ),
      isTrue,
    );
  });
}
