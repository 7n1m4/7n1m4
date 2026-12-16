// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for the Flutter vault backup/restore
// UI (DataScreen) wired directly to MockDaemonServer through a real
// DaemonClient. Covers export/inspect/import flows, error-state rendering,
// the secret-exclusion notice, and empty/corrupt archive feedback.

import 'dart:convert';
import 'dart:typed_data';

import 'package:cross_file/cross_file.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/data/data_screen.dart';
import 'package:anima_control/features/data/daemon_vault_ports.dart';

import '../support/mock_daemon_server.dart';

class _FakeVaultFilePorts implements VaultFilePorts {
  PlatformFile? pickedZip;
  Uri? saveZipResult;

  int zipPickCalls = 0;
  int zipSaveCalls = 0;

  String? lastSavedZipName;
  Uint8List? lastSavedZipBytes;

  @override
  Future<PlatformFile?> pickJsonl() async => null;

  @override
  Future<Uri?> saveJsonl(String fileName, Uint8List bytes) async => null;

  @override
  Future<PlatformFile?> pickZip() async {
    zipPickCalls++;
    return pickedZip;
  }

  @override
  Future<Uri?> saveZip(String fileName, Uint8List bytes) async {
    zipSaveCalls++;
    lastSavedZipName = fileName;
    lastSavedZipBytes = Uint8List.fromList(bytes);
    return saveZipResult;
  }
}

base class _FakePlatformFile extends PlatformFile {
  _FakePlatformFile(this.name, this.bytes, {int? length})
      : reportedLength = length;

  @override
  final String name;
  final Uint8List bytes;
  final int? reportedLength;

  @override
  Uri get uri => Uri.file('/picked/$name');

  @override
  XFile get xFile => XFile(uri.path);

  @override
  int? lengthSync() => reportedLength ?? bytes.length;

  @override
  Future<int?> length() async => reportedLength ?? bytes.length;

  @override
  Future<Uint8List> readAsBytes() async => bytes;

  @override
  Stream<Uint8List> readAsByteStream() => Stream<Uint8List>.value(bytes);
}

Future<void> _tapVisible(WidgetTester tester, Finder finder) async {
  await tester.ensureVisible(finder);
  await tester.pumpAndSettle();
  await tester.tap(finder);
  await tester.pumpAndSettle();
}

/// Confirms the import-vault confirmation dialog, which only appears when
// inspect succeeds and the archive is an airi-vault archive.
Future<void> _confirmArchiveImportDialog(WidgetTester tester) async {
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 250));
  expect(find.text('Import vault archive?'), findsOneWidget);
  await tester.tap(find.widgetWithText(FilledButton, 'Import'));
  await tester.pumpAndSettle();
}

/// Seed a session + one user turn so vault stats and archive counts are
// non-zero, then pump once so the UI can render.
Future<void> seedSession(
  WidgetTester tester,
  DaemonClient client,
) async {
  final sess = await client.sessionsCreate(title: 'Vault Backup Session');
  await client.call(
    'chat.send',
    payload: <String, dynamic>{
      'sessionId': sess.sessionId,
      'content': 'Persist this turn in vault',
    },
  );
  await tester.pump();
}

void main() {
  late DaemonClient client;
  late MockDaemonServer server;
  late VaultFilePorts previousPorts;
  late _FakeVaultFilePorts ports;

  setUp(() async {
    previousPorts = vaultFilePorts;
    ports = _FakeVaultFilePorts();
    vaultFilePorts = ports;
    final connected = await createConnectedMockClient();
    client = connected.client;
    server = connected.server;
  });

  tearDown(() {
    vaultFilePorts = previousPorts;
    client.dispose();
    server.dispose();
  });

  group('Vault backup / restore UI flow', () {
    testWidgets(
      'vault status and secret-exclusion notice render',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await seedSession(tester, client);

        await tester.pumpWidget(MaterialApp(home: DataScreen(client: client)));
        await tester.pumpAndSettle();

        expect(
          find.descendant(
            of: find.byKey(const Key('data-vault-available')),
            matching: find.text('yes'),
          ),
          findsOneWidget,
        );
        expect(
          find.descendant(
            of: find.byKey(const Key('data-secret-key-policy')),
            matching: find.text('secret keys are excluded from vault archives'),
          ),
          findsOneWidget,
        );
        expect(find.text('Vault Backup Session'), findsOneWidget);
        expect(
          server.recordedCalls.any((c) => c.action == 'vault.status'),
          isTrue,
        );
        expect(
          server.recordedCalls.any(
            (c) => c.action == 'vault.secret_key_policy',
          ),
          isTrue,
        );
      },
    );

    testWidgets(
      'export vault archive writes ZIP through fake ports',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await seedSession(tester, client);

        ports.saveZipResult = Uri.file('/tmp/airi-vault-archive.zip');
        await tester.pumpWidget(MaterialApp(home: DataScreen(client: client)));
        await tester.pumpAndSettle();

        await _tapVisible(tester, find.byKey(const Key('data-export-vault')));
        expect(ports.zipSaveCalls, 1);
        expect(ports.lastSavedZipName, 'airi-vault-archive.zip');
        expect(ports.lastSavedZipBytes, isNotEmpty);
        expect(
          find.textContaining(
            'archive bytes to /tmp/airi-vault-archive.zip.',
          ),
          findsOneWidget,
        );
        expect(
          server.recordedCalls.any((c) => c.action == 'vault.archive.collect'),
          isTrue,
        );
      },
    );

    testWidgets(
      'inspect and apply an imported airi-vault archive',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await seedSession(tester, client);

        ports.saveZipResult = Uri.file('/tmp/airi-vault-archive.zip');
        await tester.pumpWidget(MaterialApp(home: DataScreen(client: client)));
        await tester.pumpAndSettle();
        await _tapVisible(tester, find.byKey(const Key('data-export-vault')));
        expect(ports.zipSaveCalls, 1);

        ports.pickedZip = _FakePlatformFile(
          'airi-vault-archive.zip',
          ports.lastSavedZipBytes!,
        );
        await tester.ensureVisible(find.byKey(const Key('data-import-vault')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const Key('data-import-vault')));
        await _confirmArchiveImportDialog(tester);
        await tester.pump(const Duration(milliseconds: 500));
        await tester.pumpAndSettle();

        expect(
          find.text(
            'Imported airi-vault-archive.zip: 1 sessions and 2 messages added, '
            '0 sessions and 0 messages skipped.',
          ),
          findsOneWidget,
        );
        expect(
          server.recordedCalls.any((c) => c.action == 'vault.archive.inspect'),
          isTrue,
        );
        expect(
          server.recordedCalls.any((c) => c.action == 'vault.archive.apply'),
          isTrue,
        );
      },
    );

    testWidgets(
      'import rejects a non-airi-vault archive format',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await seedSession(tester, client);

        server.overrideHandler('vault.archive.inspect', (action, p) {
          return <String, dynamic>{
            'format': 'anima-vault-zip',
            'version': 1,
            'includesSecrets': false,
            'domains': const <Map<String, dynamic>>[],
            'sessionCount': 0,
            'messageCount': 0,
            'companionNames': const <String>[],
          };
        });

        ports.pickedZip = _FakePlatformFile(
          'foreign-archive.zip',
          utf8.encode('{"format":"anima-vault-zip"}'),
        );
        await tester.pumpWidget(MaterialApp(home: DataScreen(client: client)));
        await tester.pumpAndSettle();

        await tester.ensureVisible(find.byKey(const Key('data-import-vault')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const Key('data-import-vault')));
        await tester.pumpAndSettle();

        // inspect succeeds (ungated) but the format guard rejects before any
        // confirmation dialog is shown.
        expect(find.byKey(const Key('data-error')), findsOneWidget);
        expect(
          find.textContaining('is not an airi-vault archive'),
          findsOneWidget,
        );
        expect(
          server.recordedCalls.any((c) => c.action == 'vault.archive.inspect'),
          isTrue,
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'import rejects a corrupt archive payload',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await seedSession(tester, client);

        // Valid base64 wrapper over garbage JSON so inspect's decode step
        // fails server-side; no confirmation dialog is shown.
        ports.pickedZip = _FakePlatformFile(
          'corrupt-archive.zip',
          utf8.encode('not a real vault archive at all'),
        );
        await tester.pumpWidget(MaterialApp(home: DataScreen(client: client)));
        await tester.pumpAndSettle();

        await tester.ensureVisible(find.byKey(const Key('data-import-vault')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const Key('data-import-vault')));
        await tester.pumpAndSettle();

        expect(find.byKey(const Key('data-error')), findsOneWidget);
        expect(
          server.recordedCalls.any((c) => c.action == 'vault.archive.inspect'),
          isTrue,
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'import rejects an empty archive with local feedback',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await seedSession(tester, client);

        ports.pickedZip = _FakePlatformFile('empty-archive.zip', Uint8List(0));
        await tester.pumpWidget(MaterialApp(home: DataScreen(client: client)));
        await tester.pumpAndSettle();

        await tester.ensureVisible(find.byKey(const Key('data-import-vault')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const Key('data-import-vault')));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 250));

        expect(find.byKey(const Key('data-error')), findsOneWidget);
        expect(
          find.textContaining('is empty; nothing was imported'),
          findsOneWidget,
        );
        expect(
          server.recordedCalls.any((c) => c.action == 'vault.archive.inspect'),
          isFalse,
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'export and apply are denied when daemon actions are disabled',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await seedSession(tester, client);

        const deniedMsg =
            'The daemon refused this action. Ask the operator to enable it.';
        server.setAllowActions(false);

        await tester.pumpWidget(MaterialApp(home: DataScreen(client: client)));
        await tester.pumpAndSettle();

        // Export (gated collect) denied.
        await _tapVisible(tester, find.byKey(const Key('data-export-vault')));
        expect(find.byKey(const Key('data-error')), findsOneWidget);
        expect(find.text(deniedMsg), findsOneWidget);
        expect(tester.takeException(), isNull);

        // Apply (gated) denied after a successful inspect dialog open.
        ports.pickedZip = _FakePlatformFile(
          'airi-vault-archive.zip',
          utf8.encode(
            jsonEncode(<String, dynamic>{
              'format': 'airi-vault',
              'version': 1,
              'domains': <String>['chats'],
              'sessionCount': 1,
              'messageCount': 2,
              'companionNames': <String>[],
            }),
          ),
        );
        await tester.ensureVisible(find.byKey(const Key('data-import-vault')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const Key('data-import-vault')));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 250));
        expect(find.text('Import vault archive?'), findsOneWidget);
        await tester.tap(find.widgetWithText(FilledButton, 'Import'));
        await tester.pumpAndSettle();
        expect(find.byKey(const Key('data-error')), findsOneWidget);
        expect(find.text(deniedMsg), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'media scrub with backup records createBackup and reports backup path',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        await seedSession(tester, client);

        await tester.pumpWidget(MaterialApp(home: DataScreen(client: client)));
        await tester.pumpAndSettle();

        await _tapVisible(tester, find.byKey(const Key('data-scrub-history')));
        expect(find.text('Scrub session media?'), findsOneWidget);
        await tester.tap(
          find.widgetWithText(FilledButton, 'Back up and scrub'),
        );
        await tester.pumpAndSettle();

        expect(
          find.textContaining('Backup: /tmp/mock-scrub-backup.db'),
          findsOneWidget,
        );
        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'sessions.media.scrub' &&
                c.payload['createBackup'] == true,
          ),
          isTrue,
        );
      },
    );
  });
}
