// SPDX-License-Identifier: MIT

// Stateful cross-screen E2E journeys for Sessions, Memory Pillars, and Vault
// Backup / Media Scrub wired directly to MockDaemonServer through real
// DaemonClient.

import 'dart:convert';
import 'dart:typed_data';

import 'package:cross_file/cross_file.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/data/daemon_vault_ports.dart';
import 'package:anima_control/features/data/data_screen.dart';
import 'package:anima_control/features/memory/memory_screen.dart';
import 'package:anima_control/features/sessions/sessions_screen.dart';

import '../support/mock_daemon_server.dart';

class _FakeVaultFilePorts implements VaultFilePorts {
  PlatformFile? pickedJsonl;
  PlatformFile? pickedZip;
  Uri? saveJsonlResult;
  Uri? saveZipResult;

  int jsonlPickCalls = 0;
  int jsonlSaveCalls = 0;
  int zipPickCalls = 0;
  int zipSaveCalls = 0;

  String? lastSavedJsonlName;
  Uint8List? lastSavedJsonlBytes;
  String? lastSavedZipName;
  Uint8List? lastSavedZipBytes;

  @override
  Future<PlatformFile?> pickJsonl() async {
    jsonlPickCalls++;
    return pickedJsonl;
  }

  @override
  Future<Uri?> saveJsonl(String fileName, Uint8List bytes) async {
    jsonlSaveCalls++;
    lastSavedJsonlName = fileName;
    lastSavedJsonlBytes = Uint8List.fromList(bytes);
    return saveJsonlResult;
  }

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

  group('Journey 1 — Sessions Lifecycle (SessionsScreen)', () {
    testWidgets(
      'create, list, activate, fork, auto-title, retag universe, export, import, and delete',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        // Seed an initial session via sessions.create and add a user turn so
        // auto-title derives a real title from persisted messages.
        final created = await client.sessionsCreate(title: 'Initial Draft');
        final sessionId = created.sessionId;
        await client.call(
          'chat.send',
          payload: <String, dynamic>{
            'sessionId': sessionId,
            'content': 'Plan the orbital launch schedule',
          },
        );
        await tester.pump();

        await tester.pumpWidget(
          MaterialApp(home: SessionsScreen(client: client)),
        );
        await tester.pumpAndSettle();

        // 1. Listed session + core/vault counts rendered.
        expect(find.text('Initial Draft'), findsOneWidget);
        expect(
          server.recordedCalls.any((c) => c.action == 'sessions.list'),
          isTrue,
        );

        // 2. Activate session.
        final initialTile = find.widgetWithText(ListTile, 'Initial Draft');
        await _tapVisible(
          tester,
          find.descendant(
            of: initialTile,
            matching: find.byIcon(Icons.play_arrow),
          ),
        );
        expect(find.text('Activated session $sessionId'), findsOneWidget);
        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'sessions.activate' &&
                c.payload['session_id'] == sessionId,
          ),
          isTrue,
        );

        // 3. Fork session -> forked row appears in UI and daemon store.
        await _tapVisible(
          tester,
          find.descendant(
            of: find.widgetWithText(ListTile, 'Initial Draft'),
            matching: find.byIcon(Icons.call_split),
          ),
        );
        expect(find.textContaining('Forked session $sessionId into '), findsOneWidget);
        expect(find.text('Initial Draft (fork)'), findsOneWidget);
        final afterFork = await client.sessionsList();
        expect(afterFork.length, 2);

        // 4. Auto-title original session -> title updates from first message.
        await _tapVisible(
          tester,
          find.descendant(
            of: find.widgetWithText(ListTile, 'Initial Draft'),
            matching: find.byIcon(Icons.auto_fix_high),
          ),
        );
        expect(
          find.text(
            'Auto-titled session $sessionId: Plan the orbital launch schedule',
          ),
          findsOneWidget,
        );
        expect(
          find.text('Plan the orbital launch schedule'),
          findsOneWidget,
        );
        final afterTitle = await client.sessionsList();
        final titledRow = afterTitle.firstWhere((s) => s['id'] == sessionId);
        expect(titledRow['title'], 'Plan the orbital launch schedule');

        // 5. Retag universe -> dialog -> sessions.universe.set updates daemon metadata.
        await _tapVisible(
          tester,
          find.descendant(
            of: find.widgetWithText(
              ListTile,
              'Plan the orbital launch schedule',
            ),
            matching: find.byIcon(Icons.public),
          ),
        );
        expect(find.text('Set universe'), findsOneWidget);
        await tester.enterText(
          find.descendant(
            of: find.byType(AlertDialog),
            matching: find.byType(TextField),
          ),
          'universe-alpha',
        );
        await tester.tap(find.widgetWithText(FilledButton, 'Set'));
        await tester.pumpAndSettle();

        expect(
          find.text('Set universe for $sessionId: universe-alpha'),
          findsOneWidget,
        );
        final afterUniverse = await client.sessionsList();
        final taggedRow = afterUniverse.firstWhere((s) => s['id'] == sessionId);
        expect(
          (taggedRow['metadata'] as Map<String, dynamic>)['universeId'],
          'universe-alpha',
        );

        // 6. Export session -> sessions.export -> saved via VaultFilePorts.
        ports.saveJsonlResult = Uri.file('/tmp/exported-session.jsonl');
        await _tapVisible(
          tester,
          find.descendant(
            of: find.widgetWithText(
              ListTile,
              'Plan the orbital launch schedule',
            ),
            matching: find.byIcon(Icons.download),
          ),
        );
        expect(ports.jsonlSaveCalls, 1);
        expect(ports.lastSavedJsonlName, contains(sessionId));
        final exportedText = utf8.decode(ports.lastSavedJsonlBytes!);
        expect(exportedText, contains('Plan the orbital launch schedule'));
        expect(
          find.text(
            'Exported session $sessionId to /tmp/exported-session.jsonl',
          ),
          findsOneWidget,
        );

        // 7. Import JSONL snapshot -> sessions.import -> new session listed.
        final snapshotJsonl = <String>[
          jsonEncode(<String, dynamic>{
            'type': 'session',
            'id': 'imported-99',
            'title': 'Imported Archive Session',
          }),
          jsonEncode(<String, dynamic>{
            'type': 'message',
            'sessionId': 'imported-99',
            'role': 'user',
            'content': 'Restored turn from backup',
          }),
        ].join('\n');
        await _enterVisibleText(
          tester,
          find.widgetWithText(TextField, 'JSONL snapshot'),
          snapshotJsonl,
        );
        await _tapVisible(tester, find.widgetWithText(FilledButton, 'Import'));
        expect(find.textContaining('Imported snapshot (revision '), findsOneWidget);
        expect(find.text('Imported Archive Session'), findsOneWidget);

        // 8. Filter narrows rendered rows cleanly, then clearing restores all.
        await _enterVisibleText(
          tester,
          find.byKey(const Key('sessions-filter')),
          'Imported',
        );
        await tester.pumpAndSettle();
        expect(find.text('Imported Archive Session'), findsOneWidget);
        expect(find.text('Initial Draft (fork)'), findsNothing);

        await _enterVisibleText(
          tester,
          find.byKey(const Key('sessions-filter')),
          '',
        );
        await tester.pumpAndSettle();
        expect(find.text('Initial Draft (fork)'), findsOneWidget);

        // 9. Delete imported session -> confirm dialog -> removed from UI & daemon.
        await _tapVisible(
          tester,
          find.descendant(
            of: find.widgetWithText(ListTile, 'Imported Archive Session'),
            matching: find.byIcon(Icons.delete),
          ),
        );
        expect(find.text('Delete session?'), findsOneWidget);
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();

        expect(find.text('Deleted session imported-99'), findsOneWidget);
        expect(find.text('Imported Archive Session'), findsNothing);
        final finalSessions = await client.sessionsList();
        expect(finalSessions.any((s) => s['id'] == 'imported-99'), isFalse);
        expect(finalSessions.length, 2);
      },
    );
  });

  group('Journey 2 — Memory Pillars (MemoryScreen)', () {
    testWidgets(
      'journal append/search/delete, STMM upsert/rebuild/delete, echo chips create/delete, event log inspect/clear, and honest unavailable retrieval',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2600);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        // Mirror Rust gateway.rs (`echo.list` accepts empty `character_id` on
        // initial unscoped MemoryScreen load; MockDaemonServer's default
        // `_reqStr` rejects empty strings).
        final echoChips = <String, Map<String, dynamic>>{};
        server.overrideHandler('echo.upsert', (action, p) {
          final id = (p['id'] ?? '').toString();
          final charId = (p['character_id'] ?? '').toString();
          if (id.isEmpty || charId.isEmpty) {
            throw const MockRpcFailure('rpc_handler_error', 'missing fields');
          }
          echoChips[id] = <String, dynamic>{
            'id': id,
            'character_id': charId,
            'chip_json': (p['chip_json'] ?? '').toString(),
          };
          return <String, dynamic>{'ok': true};
        });
        server.overrideHandler('echo.list', (action, p) {
          final charId = (p['character_id'] ?? '').toString().trim();
          final chips = charId.isEmpty
              ? const <Map<String, dynamic>>[]
              : echoChips.values
                  .where((c) => c['character_id'] == charId)
                  .toList(growable: false);
          return <String, dynamic>{'chips': chips};
        });
        server.overrideHandler('echo.delete', (action, p) {
          final id = (p['id'] ?? '').toString();
          return <String, dynamic>{'ok': echoChips.remove(id) != null};
        });

        // Simulate daemon without retrieval/embeddings enabled to verify honest
        // unavailable retrieval UI.
        server.overrideHandler(
          'retrieval.status',
          (action, p) => <String, dynamic>{'available': false},
        );

        // Seed an event log entry so MemoryScreen displays it on initial load.
        await client.eventLogAppend(
          category: 'system',
          type: 'boot',
          source: 'daemon',
          textSummary: 'Daemon booted cleanly',
        );

        await tester.pumpWidget(
          MaterialApp(home: MemoryScreen(client: client)),
        );
        await tester.pumpAndSettle();

        // 1. Honest unavailable retrieval display.
        final retrievalTile = find.widgetWithText(
          ListTile,
          'Retrieval available',
        );
        expect(
          find.descendant(of: retrievalTile, matching: find.text('false')),
          findsOneWidget,
        );
        await _enterVisibleText(
          tester,
          find.byKey(const Key('memory-retrieval-search')),
          'stargazing',
        );
        await _tapVisible(
          tester,
          find.byKey(const Key('memory-retrieval-search-button')),
        );
        expect(find.text('No retrieved memories'), findsOneWidget);
        expect(find.text('Retrieval search complete'), findsOneWidget);
        expect(
          server.recordedCalls.any((c) => c.action == 'retrieval.search'),
          isTrue,
        );

        // 2. Event log inspect & clear.
        expect(find.text('Daemon booted cleanly'), findsOneWidget);
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Clear event log'),
        );
        expect(find.text('Daemon booted cleanly'), findsNothing);
        expect(find.text('No events'), findsOneWidget);
        expect(await client.eventLogRecent(), isEmpty);

        // 3. STMM summaries: upsert, list, rebuild, rebuild_today, ensure_yesterday, delete.
        await _enterVisibleText(
          tester,
          find.byKey(const Key('memory-summary-content')),
          'Discussed orbital mechanics and lunch plans.',
        );
        await _enterVisibleText(
          tester,
          find.byKey(const Key('memory-summary-day')),
          '2026-12-16',
        );
        await _tapVisible(
          tester,
          find.byKey(const Key('memory-summary-save')),
        );
        expect(
          find.text('Discussed orbital mechanics and lunch plans.'),
          findsOneWidget,
        );
        expect(find.text('day 2026-12-16'), findsOneWidget);
        expect((await client.stmmList()).length, 1);

        // Rebuild full STMM (AppBar build icon).
        await _tapVisible(tester, find.byIcon(Icons.build));
        expect(
          find.text(
            'Short-term memory rebuilt: 1 created, 0 updated, 0 skipped, 0 pruned',
          ),
          findsOneWidget,
        );

        // Rebuild today + ensure yesterday.
        await _tapVisible(tester, find.byKey(const Key('stmm-rebuild-today')));
        expect(
          find.text(
            'Short-term memory rebuilt today: 0 created, 1 updated, 0 skipped, 0 pruned',
          ),
          findsOneWidget,
        );
        await _tapVisible(
          tester,
          find.byKey(const Key('stmm-ensure-yesterday')),
        );
        expect(find.text('Created yesterday summary'), findsOneWidget);

        // Delete the summary.
        await _tapVisible(
          tester,
          find.byKey(const Key('memory-summary-delete')),
        );
        expect(find.text('Delete summary?'), findsOneWidget);
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();
        expect(find.text('No summaries'), findsOneWidget);
        expect(await client.stmmList(), isEmpty);

        // 4. Echo chips: set character scope -> create -> verify -> delete.
        await _enterVisibleText(
          tester,
          find.byKey(const Key('memory-character-scope')),
          'char-aria',
        );
        // Advance past the 300ms scope debounce timer.
        await tester.pump(const Duration(milliseconds: 350));
        await tester.pumpAndSettle();

        await _enterVisibleText(
          tester,
          find.byKey(const Key('memory-chip-text')),
          'Loves stargazing at midnight',
        );
        await _tapVisible(tester, find.byKey(const Key('memory-chip-add')));
        expect(find.text('Loves stargazing at midnight'), findsOneWidget);
        expect(echoChips.length, 1);
        expect(echoChips.values.first['character_id'], 'char-aria');

        await _tapVisible(tester, find.byKey(const Key('memory-chip-delete')));
        expect(find.text('Delete echo chip?'), findsOneWidget);
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();
        expect(find.text('No echo chips'), findsOneWidget);
        expect(echoChips, isEmpty);

        // 5. Journal: append two scoped entries -> search -> delete.
        await _enterVisibleText(
          tester,
          find.widgetWithText(TextField, 'New journal entry'),
          'Met Aria at the observatory',
        );
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Append journal entry'),
        );
        expect(find.text('Met Aria at the observatory'), findsOneWidget);

        await _enterVisibleText(
          tester,
          find.widgetWithText(TextField, 'New journal entry'),
          'Bought green tea at the market',
        );
        await _tapVisible(
          tester,
          find.widgetWithText(FilledButton, 'Append journal entry'),
        );
        expect(find.text('Bought green tea at the market'), findsOneWidget);

        // Search narrows via `journal.search`.
        await _enterVisibleText(
          tester,
          find.byKey(const Key('memory-search')),
          'observatory',
        );
        await tester.pump(const Duration(milliseconds: 350));
        await tester.pumpAndSettle();
        expect(find.text('Met Aria at the observatory'), findsOneWidget);
        expect(find.text('Bought green tea at the market'), findsNothing);
        expect(
          server.recordedCalls.any(
            (c) =>
                c.action == 'journal.search' &&
                c.payload['query'] == 'observatory' &&
                c.payload['character_id'] == 'char-aria',
          ),
          isTrue,
        );

        // Delete the matching journal entry.
        await _tapVisible(tester, find.byKey(const Key('memory-entry-delete')));
        expect(find.text('Delete journal entry?'), findsOneWidget);
        await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
        await tester.pumpAndSettle();
        expect(find.text('Met Aria at the observatory'), findsNothing);

        final remainingEntries = await client.journalSearch(
          characterId: 'char-aria',
        );
        expect(remainingEntries.length, 1);
        expect(
          remainingEntries.first['content'],
          'Bought green tea at the market',
        );
      },
    );
  });

  group('Journey 3 — Vault Backup & Media Scrub (DataScreen)', () {
    testWidgets(
      'vault status, export/inspect/apply archive, media scrub, and allowActions=false fail-soft',
      (WidgetTester tester) async {
        tester.view.physicalSize = const Size(1280, 2200);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.reset);

        // Seed a session + messages so vault stats and archive counts are non-zero.
        final sess = await client.sessionsCreate(title: 'Vault Backup Session');
        await client.call(
          'chat.send',
          payload: <String, dynamic>{
            'sessionId': sess.sessionId,
            'content': 'Persist this turn in vault',
          },
        );
        await tester.pump();

        // Mirror Rust daemon's `airi-vault` archive format (DataScreen rejects
        // any format other than `airi-vault`, while MockDaemonServer defaults to
        // `anima-vault-zip`). Preserve the `allowActions` gate inside override.
        server.overrideHandler('vault.archive.collect', (action, p) {
          if (!server.allowActions) {
            throw const MockRpcFailure(
              'rpc_actions_disabled',
              'gateway actions are disabled (set allowActions=true to enable)',
            );
          }
          final rawDomains = p['domains'];
          if (rawDomains is! List || rawDomains.isEmpty) {
            throw const MockRpcFailure('rpc_handler_error', 'missing domains');
          }
          final domains = rawDomains.cast<String>().toList(growable: false);
          final payload = jsonEncode(<String, dynamic>{
            'format': 'airi-vault',
            'version': 1,
            'createdAt': DateTime.now().millisecondsSinceEpoch,
            'domains': domains,
            'sessionCount': 1,
            'messageCount': 2,
            'companionNames': const <String>[],
          });
          final bytes = utf8.encode(payload);
          return <String, dynamic>{
            'archive': base64Encode(bytes),
            'bytes': bytes.length,
            'domains': domains,
          };
        });

        await tester.pumpWidget(MaterialApp(home: DataScreen(client: client)));
        await tester.pumpAndSettle();

        // 1. Inspect vault.status & vault.secret_key_policy.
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

        // 2. Export vault archive (vault.archive.collect) through fake ports.
        ports.saveZipResult = Uri.file('/tmp/airi-vault-archive.zip');
        await _tapVisible(tester, find.byKey(const Key('data-export-vault')));
        expect(ports.zipSaveCalls, 1);
        expect(ports.lastSavedZipName, 'airi-vault-archive.zip');
        expect(ports.lastSavedZipBytes, isNotEmpty);
        expect(
          find.byKey(const Key('data-status')),
          findsOneWidget,
        );
        expect(
          find.textContaining(
            'archive bytes to /tmp/airi-vault-archive.zip.',
          ),
          findsOneWidget,
        );

        // 3. Inspect & apply exported archive (vault.archive.inspect -> apply).
        ports.pickedZip = _FakePlatformFile(
          'airi-vault-archive.zip',
          ports.lastSavedZipBytes!,
        );
        await tester.ensureVisible(find.byKey(const Key('data-import-vault')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const Key('data-import-vault')));
        // DataScreen keeps `_busy = true` (spinner behind dialog) while awaiting confirmation.
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 250));
        expect(find.text('Import vault archive?'), findsOneWidget);
        expect(
          find.textContaining(
            'format airi-vault v1, 1 sessions, 2 messages, 3 domain records, 0 companions.',
          ),
          findsOneWidget,
        );
        await tester.tap(find.widgetWithText(FilledButton, 'Import'));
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

        // 4. Run sessions.media.scrub with backup.
        await _tapVisible(tester, find.byKey(const Key('data-scrub-history')));
        expect(find.text('Scrub session media?'), findsOneWidget);
        await tester.tap(
          find.widgetWithText(FilledButton, 'Back up and scrub'),
        );
        await tester.pumpAndSettle();
        expect(
          find.text(
            'Scrubbed 1 sessions: 0 images extracted, 0 bytes written. '
            'Backup: /tmp/mock-scrub-backup.db',
          ),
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

        // 5. allowActions: false fails gracefully on gated mutations without crashing.
        server.setAllowActions(false);

        const deniedMsg =
            'The daemon refused this action. Ask the operator to enable it.';

        // Export archive denied.
        await _tapVisible(tester, find.byKey(const Key('data-export-vault')));
        expect(find.byKey(const Key('data-error')), findsOneWidget);
        expect(find.text(deniedMsg), findsOneWidget);
        expect(tester.takeException(), isNull);

        // Inspect (ungated) still opens dialog, then apply (gated) fails gracefully.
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

        // Scrub history denied gracefully.
        await _tapVisible(tester, find.byKey(const Key('data-scrub-history')));
        expect(find.text('Scrub session media?'), findsOneWidget);
        await tester.tap(
          find.widgetWithText(TextButton, 'Scrub without backup'),
        );
        await tester.pumpAndSettle();
        expect(find.byKey(const Key('data-error')), findsOneWidget);
        expect(find.text(deniedMsg), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );
  });
}
