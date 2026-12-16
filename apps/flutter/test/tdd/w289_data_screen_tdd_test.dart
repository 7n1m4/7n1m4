// SPDX-License-Identifier: MIT

// TDD edge/error coverage for DataScreen not exercised by
// data_screen_test.dart / data_export_selection_test.dart: empty-id and
// empty-payload export guards, picker-cancel statuses, null/zero/stale
// picked-size guards, FormatException vs generic import failures, oversize
// archive bytes, wrong inspection format, and vault-status load failures.
// The unknown-domain toggle guard (_toggleArchiveDomain) is unreachable via
// the public widget API (tiles exist only for the allowlist); the nearest
// reachable equivalent -- a daemon reporting a `providers` domain in stats
// still never offers or sends it -- is covered below.

import 'dart:convert';
import 'dart:typed_data';

import 'package:cross_file/cross_file.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/data/data_screen.dart';
import 'package:anima_control/features/data/daemon_vault_ports.dart';

import '../support/fakes.dart';

const _snapshot = '{"type":"session","session":{"id":"s1"}}\n';
const _maxBytes = (1024 * 1024 - 8192) * 3 ~/ 4;

class _Ports implements VaultFilePorts {
  PlatformFile? pickedJsonl;
  PlatformFile? pickedZip;
  Uri? saveResult;
  Object? saveError;
  int pickJsonlCalls = 0;
  int pickZipCalls = 0;
  int saveJsonlCalls = 0;
  int saveZipCalls = 0;
  String? lastSavedName;
  Uint8List? lastSavedBytes;

  @override
  Future<PlatformFile?> pickJsonl() async {
    pickJsonlCalls++;
    return pickedJsonl;
  }

  @override
  Future<Uri?> saveJsonl(String fileName, Uint8List bytes) async {
    saveJsonlCalls++;
    lastSavedName = fileName;
    lastSavedBytes = bytes;
    if (saveError != null) throw saveError!;
    return saveResult;
  }

  @override
  Future<PlatformFile?> pickZip() async {
    pickZipCalls++;
    return pickedZip;
  }

  @override
  Future<Uri?> saveZip(String fileName, Uint8List bytes) async {
    saveZipCalls++;
    return saveResult;
  }
}

base class _FakeFile extends PlatformFile {
  _FakeFile(this.name, this.bytes, {this.syncLength, this.asyncLength});

  @override
  final String name;
  final Uint8List bytes;
  final int? syncLength;
  final int? asyncLength;
  bool syncNull = false;
  bool asyncNull = false;
  bool readThrows = false;
  int readCalls = 0;

  @override
  Uri get uri => Uri.file('/picked/$name');

  @override
  XFile get xFile => XFile(uri.path);

  @override
  int? lengthSync() {
    if (syncNull) return null;
    return syncLength ?? bytes.length;
  }

  @override
  Future<int?> length() async {
    if (asyncNull) return null;
    return asyncLength ?? bytes.length;
  }

  @override
  Future<Uint8List> readAsBytes() async {
    readCalls++;
    if (readThrows) throw StateError('read exploded');
    return bytes;
  }

  @override
  Stream<Uint8List> readAsByteStream() => Stream<Uint8List>.value(bytes);
}

class _Client extends FakeChatClient {
  Map<String, dynamic>? vault;
  bool vaultIsNull = false;
  Object? vaultError;
  int vaultStatusCalls = 0;
  int sessionsListCalls = 0;
  List<Map<String, dynamic>> sessions = <Map<String, dynamic>>[
    <String, dynamic>{'id': 's1', 'title': 'first'},
  ];
  String exportJsonl = _snapshot;
  final List<String> exportIds = <String>[];
  final List<String> importedJsonls = <String>[];
  String importStatus = 'applied';
  int? importRevision = 7;
  String archiveBase64 = 'YWJj';
  final List<List<String>> collectCalls = <List<String>>[];
  String inspectFormat = 'airi-vault';
  bool inspectSecrets = false;
  final List<String> inspectCalls = <String>[];
  final List<String> applyCalls = <String>[];

  @override
  Future<Map<String, dynamic>?> vaultStatus() async {
    vaultStatusCalls++;
    if (vaultError != null) throw vaultError!;
    if (vaultIsNull) return null;
    return vault ??
        <String, dynamic>{
          'available': true,
          'stats': <String, dynamic>{
            'chats': <String, dynamic>{'sessions': 1, 'messages': 2},
            'memory': <String, dynamic>{'summaries': 3, 'journalEntries': 4},
          },
        };
  }

  @override
  Future<List<Map<String, dynamic>>> sessionsList() async {
    sessionsListCalls++;
    return sessions;
  }

  @override
  Future<Map<String, dynamic>> vaultSecretKeyPolicy() async =>
      <String, dynamic>{'rule': 'never export secrets'};

  @override
  Future<String> sessionsExport(String sessionId) async {
    exportIds.add(sessionId);
    return exportJsonl;
  }

  @override
  Future<SessionImportResult> sessionsImport(String jsonl) async {
    importedJsonls.add(jsonl);
    return SessionImportResult(status: importStatus, revision: importRevision);
  }

  @override
  Future<VaultArchive> vaultArchiveCollect(List<String> domains) async {
    collectCalls.add(List<String>.of(domains));
    return VaultArchive(
      archive: archiveBase64,
      bytes: 3,
      domains: List<String>.of(domains),
    );
  }

  @override
  Future<VaultArchiveInspection> vaultArchiveInspect(String archive) async {
    inspectCalls.add(archive);
    return VaultArchiveInspection(
      format: inspectFormat,
      version: 1,
      includesSecrets: inspectSecrets,
      domains: const <Map<String, dynamic>>[],
      sessionCount: 1,
      messageCount: 2,
      companionCount: 0,
    );
  }

  @override
  Future<VaultArchiveApplyResult> vaultArchiveApply(String archive) async {
    applyCalls.add(archive);
    return const VaultArchiveApplyResult(
      sessionsInserted: 1,
      sessionsSkipped: 2,
      messagesInserted: 3,
      messagesSkipped: 4,
      summariesInserted: 5,
      journalEntriesInserted: 6,
      applied: <String>['chats'],
      notApplied: <String>[],
    );
  }
}

Future<void> _pump(WidgetTester tester, DaemonClient client) async {
  await tester.pumpWidget(
    MaterialApp(home: Scaffold(body: DataScreen(client: client))),
  );
  await tester.pumpAndSettle();
}

Finder _key(String key) => find.byKey(Key(key), skipOffstage: false);

Future<void> _tap(WidgetTester tester, Finder finder) async {
  final list = find.byType(ListView);
  if (list.evaluate().isNotEmpty && finder.evaluate().isEmpty) {
    await tester.drag(list, const Offset(0, -1500));
    await tester.pumpAndSettle();
  }
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  await tester.tap(finder);
  await tester.pump();
}

Future<void> _scrollToStatus(WidgetTester tester) async {
  final list = find.byType(ListView);
  if (list.evaluate().isNotEmpty) {
    await tester.drag(list, const Offset(0, 4000));
    await tester.pumpAndSettle();
  }
}

void main() {
  late _Ports ports;
  late _Client client;
  late VaultFilePorts previousPorts;

  setUp(() {
    previousPorts = vaultFilePorts;
    ports = _Ports();
    vaultFilePorts = ports;
    client = _Client();
  });

  tearDown(() {
    vaultFilePorts = previousPorts;
    client.dispose();
  });

  // --- Session export guards -------------------------------------------------

  for (final entry in <String, Map<String, dynamic>>{
    'empty id': <String, dynamic>{'id': '', 'title': 'ghost'},
    'missing id': <String, dynamic>{'title': 'ghost'},
  }.entries) {
    testWidgets('export with ${entry.key} is refused before any daemon call',
        (tester) async {
      client.sessions = <Map<String, dynamic>>[entry.value];
      ports.saveResult = Uri.file('/saved/x.jsonl');
      await _pump(tester, client);

      await _tap(tester, _key('data-export-'));
      await _scrollToStatus(tester);

      expect(
        find.text('Cannot export a session without an id.', skipOffstage: false),
        findsOneWidget,
      );
      expect(client.exportIds, isEmpty);
      expect(ports.saveJsonlCalls, 0);
      expect(_key('data-status'), findsNothing);
    });
  }

  for (final entry in <String, String>{
    'empty': '',
    'whitespace-only': '  \n\t ',
  }.entries) {
    testWidgets('${entry.key} exported JSONL saves nothing and errors',
        (tester) async {
      client.exportJsonl = entry.value;
      ports.saveResult = Uri.file('/saved/x.jsonl');
      await _pump(tester, client);

      await _tap(tester, _key('data-export-s1'));
      await _scrollToStatus(tester);

      expect(client.exportIds, <String>['s1']);
      expect(
        find.text('Session s1 exported no data; nothing was saved.',
            skipOffstage: false),
        findsOneWidget,
      );
      expect(ports.saveJsonlCalls, 0);
      expect(_key('data-status'), findsNothing);
    });
  }

  testWidgets('a throwing save location surfaces the generic save error',
      (tester) async {
    ports.saveError = StateError('save exploded');
    ports.saveResult = Uri.file('/saved/x.jsonl');
    await _pump(tester, client);

    await _tap(tester, _key('data-export-s1'));
    await _scrollToStatus(tester);

    expect(client.exportIds, <String>['s1']);
    expect(ports.saveJsonlCalls, 1);
    expect(
      find.text('Could not save the export: Bad state: save exploded',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(_key('data-status'), findsNothing);
  });

  // --- Session JSONL import guards -------------------------------------------

  testWidgets('cancelling the JSONL picker reports the cancelled status',
      (tester) async {
    ports.pickedJsonl = null;
    await _pump(tester, client);

    await _tap(tester, _key('data-import-session'));
    await _scrollToStatus(tester);

    expect(ports.pickJsonlCalls, 1);
    expect(
      find.text('Import cancelled; no file was selected.', skipOffstage: false),
      findsOneWidget,
    );
    expect(client.importedJsonls, isEmpty);
    expect(_key('data-error'), findsNothing);
  });

  testWidgets('a picked JSONL whose length is unknown is never read',
      (tester) async {
    final file = _FakeFile('backup.jsonl', utf8.encode(_snapshot))
      ..asyncNull = true;
    ports.pickedJsonl = file;
    await _pump(tester, client);

    await _tap(tester, _key('data-import-session'));
    await _scrollToStatus(tester);

    expect(
      find.text('Could not check backup.jsonl; nothing was imported.',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(file.readCalls, 0);
    expect(client.importedJsonls, isEmpty);
  });

  testWidgets('a zero-length picked JSONL is rejected before reading',
      (tester) async {
    final file = _FakeFile('backup.jsonl', utf8.encode(_snapshot),
        asyncLength: 0);
    ports.pickedJsonl = file;
    await _pump(tester, client);

    await _tap(tester, _key('data-import-session'));
    await _scrollToStatus(tester);

    expect(
      find.text('backup.jsonl is empty; nothing was imported.',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(file.readCalls, 0);
    expect(client.importedJsonls, isEmpty);
  });

  testWidgets('invalid UTF-8 takes the FormatException branch, not generic',
      (tester) async {
    ports.pickedJsonl =
        _FakeFile('backup.jsonl', Uint8List.fromList(const <int>[0xff, 0xfe, 0x41]));
    await _pump(tester, client);

    await _tap(tester, _key('data-import-session'));
    await _scrollToStatus(tester);

    expect(
      find.textContaining('backup.jsonl is not valid UTF-8:',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(
      find.textContaining('Could not read backup.jsonl', skipOffstage: false),
      findsNothing,
    );
    expect(client.importedJsonls, isEmpty);
  });

  testWidgets('a read failure takes the generic catch branch', (tester) async {
    final file = _FakeFile('backup.jsonl', utf8.encode(_snapshot))
      ..readThrows = true;
    ports.pickedJsonl = file;
    await _pump(tester, client);

    await _tap(tester, _key('data-import-session'));
    await _scrollToStatus(tester);

    expect(file.readCalls, 1);
    expect(
      find.text('Could not read backup.jsonl: Bad state: read exploded',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(
      find.textContaining('is not valid UTF-8', skipOffstage: false),
      findsNothing,
    );
    expect(client.importedJsonls, isEmpty);
  });

  testWidgets('an applied import without a revision reports revision ?', (
    tester,
  ) async {
    client.importRevision = null;
    ports.pickedJsonl = _FakeFile('backup.jsonl', utf8.encode(_snapshot));
    await _pump(tester, client);

    await _tap(tester, _key('data-import-session'));
    await _scrollToStatus(tester);

    expect(client.importedJsonls, hasLength(1));
    expect(
      find.text('Imported backup.jsonl (revision ?).', skipOffstage: false),
      findsOneWidget,
    );
    expect(_key('data-error'), findsNothing);
  });

  // --- Vault archive import guards -------------------------------------------

  testWidgets('cancelling the ZIP picker reports the cancelled status',
      (tester) async {
    ports.pickedZip = null;
    await _pump(tester, client);

    await _tap(tester, _key('data-import-vault'));
    await _scrollToStatus(tester);

    expect(ports.pickZipCalls, 1);
    expect(
      find.text('Archive import cancelled; no file was selected.',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(client.inspectCalls, isEmpty);
    expect(client.applyCalls, isEmpty);
    expect(_key('data-error'), findsNothing);
  });

  testWidgets('a picked ZIP whose size is unknown is never read or inspected',
      (tester) async {
    final file = _FakeFile('vault.zip', utf8.encode('abc'))
      ..syncNull = true
      ..asyncNull = true;
    ports.pickedZip = file;
    await _pump(tester, client);

    await _tap(tester, _key('data-import-vault'));
    await _scrollToStatus(tester);

    expect(
      find.text('Could not check vault.zip size; nothing was imported.',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(file.readCalls, 0);
    expect(client.inspectCalls, isEmpty);
  });

  testWidgets('a zero-size picked ZIP is rejected before reading', (
    tester,
  ) async {
    final file = _FakeFile('vault.zip', utf8.encode('abc'), syncLength: 0);
    ports.pickedZip = file;
    await _pump(tester, client);

    await _tap(tester, _key('data-import-vault'));
    await _scrollToStatus(tester);

    expect(
      find.text('vault.zip is empty; nothing was imported.',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(file.readCalls, 0);
    expect(client.inspectCalls, isEmpty);
  });

  testWidgets('a ZIP that reads back empty is rejected after the read re-check',
      (tester) async {
    final file = _FakeFile('vault.zip', Uint8List(0),
        syncLength: 5, asyncLength: 5);
    ports.pickedZip = file;
    await _pump(tester, client);

    await _tap(tester, _key('data-import-vault'));
    await _scrollToStatus(tester);

    expect(file.readCalls, 1);
    expect(
      find.text('vault.zip is empty; nothing was imported.',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(client.inspectCalls, isEmpty);
    expect(client.applyCalls, isEmpty);
  });

  testWidgets('stale small ZIP length cannot bypass the oversize byte guard',
      (tester) async {
    final file = _FakeFile('vault.zip', Uint8List(_maxBytes + 1),
        syncLength: 10, asyncLength: 10);
    ports.pickedZip = file;
    await _pump(tester, client);

    await _tap(tester, _key('data-import-vault'));
    await _scrollToStatus(tester);

    expect(
      find.text('vault.zip exceeds the $_maxBytes byte limit; nothing was imported.',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(client.inspectCalls, isEmpty);
    expect(client.applyCalls, isEmpty);
  });

  testWidgets('a non airi-vault inspection format is refused with no dialog',
      (tester) async {
    client.inspectFormat = 'some-other-format';
    ports.pickedZip = _FakeFile('vault.zip', utf8.encode('abc'));
    await _pump(tester, client);

    await _tap(tester, _key('data-import-vault'));
    await tester.pumpAndSettle();
    await _scrollToStatus(tester);

    expect(client.inspectCalls, hasLength(1));
    expect(
      find.text('vault.zip is not an airi-vault archive; nothing was imported.',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(find.text('Import vault archive?', skipOffstage: false), findsNothing);
    expect(client.applyCalls, isEmpty);
  });

  // --- Vault archive export guard --------------------------------------------

  testWidgets('an oversize daemon archive is never handed to saveZip',
      (tester) async {
    client.archiveBase64 = base64.encode(Uint8List(_maxBytes + 1));
    ports.saveResult = Uri.file('/saved/airi-vault-archive.zip');
    await _pump(tester, client);

    await _tap(tester, _key('data-export-vault'));
    await _scrollToStatus(tester);

    expect(client.collectCalls, hasLength(1));
    expect(ports.saveZipCalls, 0);
    expect(
      find.text(
          'The daemon archive exceeds the $_maxBytes byte limit; nothing was saved.',
          skipOffstage: false),
      findsOneWidget,
    );
    expect(_key('data-status'), findsNothing);
  });

  // --- Vault load failures -----------------------------------------------------

  testWidgets('a null vault.status payload shows unavailable but keeps sessions',
      (tester) async {
    client.vaultIsNull = true;
    await _pump(tester, client);

    expect(
      find.text('Vault is not available on this daemon.', skipOffstage: false),
      findsOneWidget,
    );
    expect(client.sessionsListCalls, greaterThanOrEqualTo(1));
    expect(find.text('first', skipOffstage: false), findsOneWidget);
    final trailing = tester
        .widget<ListTile>(_key('data-vault-available'))
        .trailing! as Text;
    expect(trailing.data, 'no');
  });

  testWidgets('a failed vault.status stops the load before sessions.list', (
    tester,
  ) async {
    client.vaultError = const DaemonClientException(
      kind: DaemonFailureKind.transport,
      message: 'status exploded',
    );
    await _pump(tester, client);

    expect(client.vaultStatusCalls, 1);
    expect(client.sessionsListCalls, 0);
    expect(
      find.text('status exploded', skipOffstage: false),
      findsOneWidget,
    );
    expect(
      find.text('No sessions to export', skipOffstage: false),
      findsOneWidget,
    );
  });

  // --- Unknown-domain guard (nearest reachable equivalent) -------------------

  testWidgets('a providers domain in vault stats is never offered or sent',
      (tester) async {
    client.vault = <String, dynamic>{
      'available': true,
      'stats': <String, dynamic>{
        'providers': <String, dynamic>{'bytes': 999},
        'characters': <String, dynamic>{'bytes': 128},
      },
    };
    ports.saveResult = Uri.file('/saved/airi-vault-archive.zip');
    await _pump(tester, client);

    expect(_key('data-archive-domain-providers'), findsNothing);

    await _tap(tester, _key('data-export-vault'));
    await _scrollToStatus(tester);

    expect(client.collectCalls, hasLength(1));
    expect(client.collectCalls.single,
        <String>['characters', 'chats', 'memory']);
    expect(client.collectCalls.single, isNot(contains('providers')));
    expect(ports.saveZipCalls, 1);
  });
}
