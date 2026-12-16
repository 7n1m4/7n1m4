// SPDX-License-Identifier: MIT

// TDD coverage for SessionsScreen export/delete/activate edge paths (W287)
// not covered by the happy-path sessions_ui/delete/import tests:
//  - _export success saves the daemon JSONL through the injected
//    VaultFilePorts seam, with the session id sanitized into the file name.
//  - Empty / whitespace-only JSONL is an exact error and saves nothing.
//  - DaemonClientException from sessions.export (RPC failure and an invalid
//    reply shape) surfaces its message and saves nothing.
//  - A generic save failure surfaces "Could not save the export: ...".
//  - A cancelled save picker reports the export was not saved.
//  - _safeFileName via the saved file name: unsafe runs collapse to '-',
//    dots/underscores/hyphens are preserved, an empty id falls back to
//    'session', and an all-unsafe id collapses to a single '-'.
//  - DaemonClientException from sessions.activate / sessions.delete is
//    shown as an error and leaves the row in place without a refresh.
//  - Cancelling the delete confirmation dialog issues no delete RPC.
//  - While an export is in flight the screen shows its busy indicator.
// The daemon is replaced by a recording FakeChatClient and the file picker
// by a recording VaultFilePorts double; no platform dialog is ever opened.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/data/daemon_vault_ports.dart';
import 'package:anima_control/features/sessions/sessions_screen.dart';

import '../support/fakes.dart';

const _jsonl = '{"type":"session","session":{"id":"s1"}}\n';

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);

RpcReply _err(String action, String code, String message) => RpcReply(
      action: action,
      ok: false,
      error: RpcError(code: code, message: message),
    );

/// Recording client. Defaults serve the initial load; the knobs below steer
/// the export / activate / delete verbs into their failure branches.
class _Client extends FakeChatClient {
  _Client({List<Map<String, dynamic>>? sessions})
      : sessions = sessions ??
            <Map<String, dynamic>>[
              <String, dynamic>{'id': 's1', 'title': 'First session'},
            ];

  final List<(String, Map<String, dynamic>?)> calls =
      <(String, Map<String, dynamic>?)>[];
  List<Map<String, dynamic>> sessions;

  String exportJsonl = _jsonl;
  String? exportError;
  bool exportInvalidReply = false;
  Completer<RpcReply>? exportCompleter;
  String? activateError;
  String? deleteError;

  int count(String action) => calls.where((c) => c.$1 == action).length;

  @override
  Future<RpcReply> call(String action,
      {Map<String, dynamic>? payload}) async {
    calls.add((action, payload));
    if (action == 'core.status') {
      return _ok(action, <String, dynamic>{
        'sessionCount': sessions.length,
        'messageCount': 3,
      });
    }
    if (action == 'vault.status') {
      return _ok(action, <String, dynamic>{
        'stats': <String, dynamic>{
          'chats': <String, dynamic>{'sessions': sessions.length, 'messages': 3},
        },
      });
    }
    if (action == 'sessions.list') {
      return _ok(action, <String, dynamic>{
        'sessions': sessions,
        'truncated': false,
      });
    }
    if (action == 'sessions.export') {
      final pending = exportCompleter;
      if (pending != null) return pending.future;
      if (exportError != null) {
        return _err(action, 'export_failed', exportError!);
      }
      if (exportInvalidReply) return _ok(action, <String, dynamic>{});
      return _ok(action, <String, dynamic>{'jsonl': exportJsonl});
    }
    if (action == 'sessions.activate') {
      if (activateError != null) {
        return _err(action, 'activate_denied', activateError!);
      }
      return _ok(action, <String, dynamic>{
        'session_id': payload?['session_id'],
      });
    }
    if (action == 'sessions.delete') {
      if (deleteError != null) {
        return _err(action, 'delete_denied', deleteError!);
      }
      return _ok(action, <String, dynamic>{'deleted': true});
    }
    return _ok(action, <String, dynamic>{});
  }
}

/// Recording VaultFilePorts double: stands in for the OS save dialog.
class _Ports implements VaultFilePorts {
  Uri? saveResult = Uri.file('/exports/saved.jsonl');
  Object? saveError;
  final List<(String, Uint8List)> saves = <(String, Uint8List)>[];

  @override
  Future<PlatformFile?> pickJsonl() async => null;

  @override
  Future<Uri?> saveJsonl(String fileName, Uint8List bytes) async {
    saves.add((fileName, bytes));
    if (saveError != null) throw saveError!;
    return saveResult;
  }

  @override
  Future<PlatformFile?> pickZip() async => null;

  @override
  Future<Uri?> saveZip(String fileName, Uint8List bytes) async => null;
}

Future<_Client> _pump(WidgetTester tester, _Client client) async {
  final view = tester.view;
  view.physicalSize = const Size(1200, 2400);
  view.devicePixelRatio = 1;
  addTearDown(view.resetPhysicalSize);
  addTearDown(view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(home: SessionsScreen(client: client)),
  );
  await tester.pump();
  await tester.pump();
  await tester.pump();
  return client;
}

Future<void> _tapExport(WidgetTester tester) async {
  await tester.tap(find.byTooltip('Export session as JSONL').first);
  await tester.pump();
  await tester.pump();
}

void main() {
  late VaultFilePorts previousPorts;
  late _Ports ports;

  setUp(() {
    previousPorts = vaultFilePorts;
    ports = _Ports();
    vaultFilePorts = ports;
  });

  tearDown(() {
    vaultFilePorts = previousPorts;
  });

  _Client makeClient({List<Map<String, dynamic>>? sessions}) {
    final client = _Client(sessions: sessions);
    addTearDown(client.dispose);
    return client;
  }

  Map<String, dynamic> row(String id, String title) =>
      <String, dynamic>{'id': id, 'title': title};

  testWidgets('export success saves daemon JSONL bytes and reports the path',
      (tester) async {
    final client = makeClient();
    ports.saveResult = Uri.file('/exports/anima-session-s1.jsonl');
    await _pump(tester, client);

    await _tapExport(tester);

    expect(client.calls.where((c) => c.$1 == 'sessions.export').single.$2,
        <String, dynamic>{'session_id': 's1'});
    expect(ports.saves, hasLength(1));
    expect(ports.saves.single.$1, 'anima-session-s1.jsonl');
    expect(utf8.decode(ports.saves.single.$2), _jsonl);
    expect(
      find.text('Exported session s1 to /exports/anima-session-s1.jsonl'),
      findsOneWidget,
    );
    expect(find.byType(CircularProgressIndicator), findsNothing);
  });

  for (final (label, body) in <(String, String)>[
    ('empty', ''),
    ('whitespace-only', '  \n\t '),
  ]) {
    testWidgets('export of $label JSONL errors exactly and saves nothing',
        (tester) async {
      final client = makeClient()..exportJsonl = body;
      await _pump(tester, client);

      await _tapExport(tester);

      expect(
        find.text('Session s1 exported no data; nothing was saved.'),
        findsOneWidget,
      );
      expect(ports.saves, isEmpty);
      expect(find.textContaining('Exported session'), findsNothing);
      expect(find.text('First session'), findsOneWidget);
    });
  }

  testWidgets('export RPC failure surfaces the daemon message, saves nothing',
      (tester) async {
    final client = makeClient()..exportError = 'export boom';
    await _pump(tester, client);

    await _tapExport(tester);

    expect(find.text('export boom'), findsOneWidget);
    expect(ports.saves, isEmpty);
    expect(find.textContaining('Exported session'), findsNothing);
    expect(find.text('First session'), findsOneWidget);
  });

  testWidgets('export reply without jsonl surfaces the protocol error',
      (tester) async {
    final client = makeClient()..exportInvalidReply = true;
    await _pump(tester, client);

    await _tapExport(tester);

    expect(find.text('Invalid sessions.export reply.'), findsOneWidget);
    expect(ports.saves, isEmpty);
    expect(find.textContaining('Exported session'), findsNothing);
  });

  testWidgets('generic save failure surfaces Could not save the export',
      (tester) async {
    final client = makeClient();
    ports.saveError = StateError('disk full');
    await _pump(tester, client);

    await _tapExport(tester);

    expect(
      find.text('Could not save the export: Bad state: disk full'),
      findsOneWidget,
    );
    expect(ports.saves, hasLength(1));
    expect(find.textContaining('Exported session'), findsNothing);
    // Busy cleared: the row (and its actions) is back.
    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(find.text('First session'), findsOneWidget);
  });

  testWidgets('cancelled save picker reports the session was not saved',
      (tester) async {
    final client = makeClient();
    ports.saveResult = null;
    await _pump(tester, client);

    await _tapExport(tester);

    expect(
      find.text('Export cancelled: session s1 was not saved.'),
      findsOneWidget,
    );
    expect(ports.saves, hasLength(1));
    expect(find.textContaining('Exported session s1 to'), findsNothing);
  });

  testWidgets('retry after a failed export clears the error and succeeds',
      (tester) async {
    final client = makeClient()..exportError = 'export boom';
    await _pump(tester, client);

    await _tapExport(tester);
    expect(find.text('export boom'), findsOneWidget);

    client.exportError = null;
    await _tapExport(tester);

    expect(find.text('export boom'), findsNothing);
    expect(
      find.text('Exported session s1 to /exports/saved.jsonl'),
      findsOneWidget,
    );
    expect(ports.saves, hasLength(1));
  });

  testWidgets('export in flight shows the busy indicator until it lands',
      (tester) async {
    final client = makeClient();
    final pending = Completer<RpcReply>();
    addTearDown(() {
      if (!pending.isCompleted) {
        pending.complete(_ok('sessions.export',
            <String, dynamic>{'jsonl': _jsonl}));
      }
    });
    client.exportCompleter = pending;
    await _pump(tester, client);

    await tester.tap(find.byTooltip('Export session as JSONL').first);
    await tester.pump();

    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(find.text('First session'), findsNothing);
    expect(ports.saves, isEmpty);

    pending.complete(
        _ok('sessions.export', <String, dynamic>{'jsonl': _jsonl}));
    await tester.pump();
    await tester.pump();

    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(
      find.text('Exported session s1 to /exports/saved.jsonl'),
      findsOneWidget,
    );
    expect(ports.saves.single.$1, 'anima-session-s1.jsonl');
  });

  testWidgets('unsafe filename characters collapse to single dashes',
      (tester) async {
    final client = makeClient(sessions: <Map<String, dynamic>>[
      row('a/b c:d*e', 'Slashy session'),
    ]);
    await _pump(tester, client);

    await _tapExport(tester);

    expect(ports.saves.single.$1, 'anima-session-a-b-c-d-e.jsonl');
    expect(
      find.textContaining('Exported session a/b c:d*e to'),
      findsOneWidget,
    );
  });

  testWidgets('dots, underscores and hyphens survive filename sanitizing',
      (tester) async {
    final client = makeClient(sessions: <Map<String, dynamic>>[
      row('s.1_2-3', 'Dotted session'),
    ]);
    await _pump(tester, client);

    await _tapExport(tester);

    expect(ports.saves.single.$1, 'anima-session-s.1_2-3.jsonl');
  });

  testWidgets('empty session id falls back to the session file name',
      (tester) async {
    final client = makeClient(sessions: <Map<String, dynamic>>[
      row('', 'Id-less session'),
    ]);
    await _pump(tester, client);

    await _tapExport(tester);

    expect(ports.saves.single.$1, 'anima-session-session.jsonl');
    expect(find.textContaining('Exported session'), findsOneWidget);
  });

  testWidgets('all-unsafe session id collapses to a single dash in the name',
      (tester) async {
    final client = makeClient(sessions: <Map<String, dynamic>>[
      row('///', 'Slashes session'),
    ]);
    await _pump(tester, client);

    await _tapExport(tester);

    // '///' is one unsafe run, so it becomes '-' rather than vanishing.
    expect(ports.saves.single.$1, 'anima-session--.jsonl');
    expect(find.textContaining('Exported session /// to'), findsOneWidget);
  });

  testWidgets('activate failure shows the daemon error and keeps the row',
      (tester) async {
    final client = makeClient()..activateError = 'activate denied';
    await _pump(tester, client);

    await tester.tap(find.byTooltip('Activate session').first);
    await tester.pump();
    await tester.pump();

    expect(
      client.calls.where((c) => c.$1 == 'sessions.activate').single.$2,
      <String, dynamic>{'session_id': 's1'},
    );
    expect(find.text('activate denied'), findsOneWidget);
    expect(find.textContaining('Activated session'), findsNothing);
    expect(find.text('First session'), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsNothing);
  });

  testWidgets('delete failure shows the daemon error and skips the refresh',
      (tester) async {
    final client = makeClient(sessions: <Map<String, dynamic>>[
      row('s1', 'First session'),
      row('s2', 'Second session'),
    ])
      ..deleteError = 'delete denied';
    await _pump(tester, client);
    final listCallsBefore = client.count('sessions.list');

    await tester.tap(find.byTooltip('Delete session').last);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pump();
    await tester.pump();

    expect(
      client.calls.where((c) => c.$1 == 'sessions.delete').single.$2,
      <String, dynamic>{'sessionId': 's2'},
    );
    expect(find.text('delete denied'), findsOneWidget);
    expect(find.textContaining('Deleted session'), findsNothing);
    expect(find.text('First session'), findsOneWidget);
    expect(find.text('Second session'), findsOneWidget);
    expect(client.count('sessions.list'), listCallsBefore);
  });

  testWidgets('cancelling the delete dialog issues no delete and keeps rows',
      (tester) async {
    final client = makeClient(sessions: <Map<String, dynamic>>[
      row('s1', 'First session'),
      row('s2', 'Second session'),
    ]);
    await _pump(tester, client);

    await tester.tap(find.byTooltip('Delete session').first);
    await tester.pumpAndSettle();
    expect(find.text('Delete session?'), findsOneWidget);
    await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
    await tester.pumpAndSettle();

    expect(client.count('sessions.delete'), 0);
    expect(find.text('First session'), findsOneWidget);
    expect(find.text('Second session'), findsOneWidget);
    expect(find.textContaining('Deleted session'), findsNothing);
  });
}
