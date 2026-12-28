// SPDX-License-Identifier: MIT
// W288: error/edge paths for MemoryScreen not covered by the happy-path
// suites — delete-dialog cancel vs confirm (per type), confirm+daemon-error,
// chip-create guards, empty-append no-op, retrieval search success/error,
// and load error states. All daemon replies are driven through the
// FakeChatClient `call` seam; `ok:false` replies become
// DaemonClientException via the real client's `_callOk`.

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/memory/memory_screen.dart';

import '../support/fakes.dart';

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);

RpcReply _err(String action, String message) => RpcReply(
      action: action,
      ok: false,
      error: RpcError(code: 'w288', message: message),
    );

class _MemoryFake extends FakeChatClient {
  final calls = <({String action, Map<String, dynamic>? payload})>[];

  final summaries = <Map<String, dynamic>>[
    <String, dynamic>{
      'id': 'sum-1',
      'day': '2026-12-01',
      'content': 'summary alpha',
    },
  ];
  final entries = <Map<String, dynamic>>[
    <String, dynamic>{'id': 'e1', 'kind': 'note', 'content': 'entry alpha'},
    <String, dynamic>{'id': 'e2', 'kind': 'note', 'content': 'entry beta'},
  ];
  final chips = <Map<String, dynamic>>[
    <String, dynamic>{
      'id': 'chip-1',
      'character_id': 'char-1',
      'chip_json': '{"content":"chip alpha","type":"mood"}',
    },
  ];

  /// action -> exact daemon error message to return as `ok:false`.
  final failWith = <String, String>{};
  bool vaultNull = false;
  bool deleteAlreadyGone = false;

  List<({String action, Map<String, dynamic>? payload})> callsFor(String a) =>
      calls.where((c) => c.action == a).toList();

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    calls.add((
      action: 'settings.get',
      payload: <String, dynamic>{'section': section},
    ));
    return <String, dynamic>{'remoteSyncEnabled': false};
  }

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action: action, payload: payload));
    final fail = failWith[action];
    if (fail != null) return _err(action, fail);
    switch (action) {
      case 'vault.status':
        if (vaultNull) return _ok(action, null);
        return _ok(action, <String, dynamic>{
          'available': true,
          'stats': <String, dynamic>{
            'memory': <String, dynamic>{
              'summaries': summaries.length,
              'journalEntries': entries.length,
            },
          },
        });
      case 'stmm.list':
        return _ok(action, <String, dynamic>{'summaries': summaries});
      case 'journal.search':
        return _ok(action, <String, dynamic>{'entries': entries});
      case 'retrieval.status':
        return _ok(action, <String, dynamic>{'available': true});
      case 'event_log.recent':
        return _ok(action, <String, dynamic>{'events': <Map<String, dynamic>>[]});
      case 'echo.list':
        return _ok(action, <String, dynamic>{'chips': chips});
      case 'stmm.delete':
        if (!deleteAlreadyGone) {
          summaries.removeWhere((s) => s['id'] == payload?['id']);
        }
        return _ok(action, <String, dynamic>{'deleted': !deleteAlreadyGone});
      case 'journal.delete':
        if (!deleteAlreadyGone) {
          entries.removeWhere((e) => e['id'] == payload?['id']);
        }
        return _ok(action, <String, dynamic>{'deleted': !deleteAlreadyGone});
      case 'echo.delete':
        if (!deleteAlreadyGone) {
          chips.removeWhere((c) => c['id'] == payload?['id']);
        }
        return _ok(action, <String, dynamic>{'ok': !deleteAlreadyGone});
      case 'echo.upsert':
        chips.insert(0, <String, dynamic>{
          'id': payload?['id'],
          'character_id': payload?['character_id'],
          'chip_json': payload?['chip_json'],
        });
        return _ok(action, <String, dynamic>{'ok': true});
      case 'journal.append':
        final id = 'entry-${entries.length + 1}';
        entries.add(<String, dynamic>{
          'id': id,
          'kind': payload?['kind'] ?? 'note',
          'content': payload?['content'],
        });
        return _ok(action, <String, dynamic>{'id': id});
      case 'retrieval.search':
        return _ok(action, <String, dynamic>{
          'entries': <Map<String, dynamic>>[
            <String, dynamic>{
              'content': 'retrieved alpha for ${payload?['query']}',
              'kind': 'note',
            },
          ],
        });
      default:
        return _ok(action, <String, dynamic>{});
    }
  }
}

Future<_MemoryFake> _pump(WidgetTester tester, {_MemoryFake? client}) async {
  final c = client ?? _MemoryFake();
  addTearDown(c.dispose);
  // Tall surface: SingleChildScrollView builds every row, and a 4000px
  // viewport keeps fields/delete buttons tappable without scrolling.
  tester.view.physicalSize = const Size(1000, 4000);
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  await tester.pumpWidget(
    MaterialApp(home: Scaffold(body: MemoryScreen(client: c))),
  );
  await tester.pumpAndSettle();
  return c;
}

Future<void> _tapCancel(WidgetTester tester) async {
  await tester.tap(find.widgetWithText(TextButton, 'Cancel'));
  await tester.pumpAndSettle();
}

Future<void> _tapConfirmDelete(WidgetTester tester) async {
  await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
  await tester.pumpAndSettle();
}

void main() {
  group('delete dialogs: cancel leaves data and issues no delete RPC', () {
    testWidgets('summary cancel', (tester) async {
      final client = await _pump(tester);
      expect(find.text('summary alpha'), findsOneWidget);

      await tester.tap(find.byKey(const Key('memory-summary-delete')));
      await tester.pumpAndSettle();
      expect(find.text('Delete summary?'), findsOneWidget);
      expect(
        find.text('Delete the summary for 2026-12-01? This cannot be undone.'),
        findsOneWidget,
      );

      await _tapCancel(tester);
      expect(find.text('Delete summary?'), findsNothing);
      expect(client.callsFor('stmm.delete'), isEmpty);
      expect(find.text('summary alpha'), findsOneWidget);
    });

    testWidgets('journal entry cancel', (tester) async {
      final client = await _pump(tester);
      await tester.tap(find.byKey(const Key('memory-entry-delete')).first);
      await tester.pumpAndSettle();
      expect(find.text('Delete journal entry?'), findsOneWidget);
      expect(
        find.text('Delete journal entry e1? This cannot be undone.'),
        findsOneWidget,
      );

      await _tapCancel(tester);
      expect(client.callsFor('journal.delete'), isEmpty);
      expect(find.text('entry alpha'), findsOneWidget);
      expect(find.text('entry beta'), findsOneWidget);
    });

    testWidgets('echo chip cancel', (tester) async {
      final client = await _pump(tester);
      await tester.tap(find.byKey(const Key('memory-chip-delete')).first);
      await tester.pumpAndSettle();
      expect(find.text('Delete echo chip?'), findsOneWidget);
      expect(
        find.textContaining('Delete chip "chip alpha"?'),
        findsOneWidget,
      );

      await _tapCancel(tester);
      expect(client.callsFor('echo.delete'), isEmpty);
      expect(find.text('chip alpha'), findsOneWidget);
    });
  });

  group('delete dialogs: confirm success / already-gone', () {
    testWidgets('summary confirm deletes and reports day', (tester) async {
      final client = await _pump(tester);
      await tester.tap(find.byKey(const Key('memory-summary-delete')));
      await tester.pumpAndSettle();
      await _tapConfirmDelete(tester);

      expect(client.callsFor('stmm.delete').single.payload,
          <String, dynamic>{'id': 'sum-1'});
      expect(find.text('Deleted summary for 2026-12-01'), findsOneWidget);
      expect(find.text('summary alpha'), findsNothing);
    });

    testWidgets('summary confirm already-gone reports that', (tester) async {
      final client = _MemoryFake()..deleteAlreadyGone = true;
      await _pump(tester, client: client);
      await tester.tap(find.byKey(const Key('memory-summary-delete')));
      await tester.pumpAndSettle();
      await _tapConfirmDelete(tester);

      expect(client.callsFor('stmm.delete').single.payload,
          <String, dynamic>{'id': 'sum-1'});
      expect(
        find.text('Summary for 2026-12-01 was already gone'),
        findsOneWidget,
      );
      client.summaries[0] = <String, dynamic>{
        ...client.summaries.single,
        'day': '',
      };

      await tester.tap(find.byKey(const Key('memory-entry-delete')).first);
      await tester.pumpAndSettle();
      await _tapConfirmDelete(tester);
      expect(client.callsFor('journal.delete').single.payload,
          <String, dynamic>{'id': 'e1'});
      expect(find.text('Journal entry e1 was already gone'), findsOneWidget);
      expect(find.text('entry alpha'), findsOneWidget);

      await tester.tap(find.byKey(const Key('memory-chip-delete')).first);
      await tester.pumpAndSettle();
      await _tapConfirmDelete(tester);
      expect(client.callsFor('echo.delete').single.payload,
          <String, dynamic>{'id': 'chip-1'});
      expect(find.text('Echo chip "chip alpha" was already gone'), findsOneWidget);
      expect(find.text('chip alpha'), findsOneWidget);

      await tester.tap(find.byKey(const Key('memory-summary-delete')));
      await tester.pumpAndSettle();
      await _tapConfirmDelete(tester);
      expect(client.callsFor('stmm.delete').last.payload,
          <String, dynamic>{'id': 'sum-1'});
      expect(find.text('Summary for sum-1 was already gone'), findsOneWidget);
    });

    testWidgets('journal entry confirm deletes only that entry', (tester) async {
      final client = await _pump(tester);
      await tester.tap(find.byKey(const Key('memory-entry-delete')).first);
      await tester.pumpAndSettle();
      await _tapConfirmDelete(tester);

      expect(client.callsFor('journal.delete').single.payload,
          <String, dynamic>{'id': 'e1'});
      expect(find.text('Deleted journal entry e1'), findsOneWidget);
      expect(find.text('entry alpha'), findsNothing);
      expect(find.text('entry beta'), findsOneWidget);
    });

    testWidgets('echo chip confirm deletes and reports content', (tester) async {
      final client = await _pump(tester);
      await tester.tap(find.byKey(const Key('memory-chip-delete')).first);
      await tester.pumpAndSettle();
      await _tapConfirmDelete(tester);

      expect(client.callsFor('echo.delete').single.payload,
          <String, dynamic>{'id': 'chip-1'});
      expect(find.text('Deleted echo chip "chip alpha"'), findsOneWidget);
      expect(find.text('chip alpha'), findsNothing);
    });
  });

  group('delete dialogs: confirm + DaemonClientException shows exact message', () {
    testWidgets('summary delete error keeps summary', (tester) async {
      final client = _MemoryFake()
        ..failWith['stmm.delete'] = 'summary delete refused w288';
      await _pump(tester, client: client);
      await tester.tap(find.byKey(const Key('memory-summary-delete')));
      await tester.pumpAndSettle();
      await _tapConfirmDelete(tester);

      expect(client.callsFor('stmm.delete').single.payload,
          <String, dynamic>{'id': 'sum-1'});
      expect(find.text('summary delete refused w288'), findsOneWidget);
      expect(find.text('summary alpha'), findsOneWidget);
    });

    testWidgets('journal delete error keeps entry', (tester) async {
      final client = _MemoryFake()
        ..failWith['journal.delete'] = 'journal delete refused w288';
      await _pump(tester, client: client);
      await tester.tap(find.byKey(const Key('memory-entry-delete')).first);
      await tester.pumpAndSettle();
      await _tapConfirmDelete(tester);

      expect(client.callsFor('journal.delete').single.payload,
          <String, dynamic>{'id': 'e1'});
      expect(find.text('journal delete refused w288'), findsOneWidget);
      expect(find.text('entry alpha'), findsOneWidget);
    });

    testWidgets('echo chip delete error keeps chip', (tester) async {
      final client = _MemoryFake()
        ..failWith['echo.delete'] = 'chip delete refused w288';
      await _pump(tester, client: client);
      await tester.tap(find.byKey(const Key('memory-chip-delete')).first);
      await tester.pumpAndSettle();
      await _tapConfirmDelete(tester);

      expect(client.callsFor('echo.delete').single.payload,
          <String, dynamic>{'id': 'chip-1'});
      expect(find.text('chip delete refused w288'), findsOneWidget);
      expect(find.text('chip alpha'), findsOneWidget);
    });
  });

  group('chip create guard: exact message, no echo.upsert RPC', () {
    const guard = 'Enter a character id (scope) and chip text to add a chip.';

    testWidgets('both empty', (tester) async {
      final client = await _pump(tester);
      await tester.tap(find.byKey(const Key('memory-chip-add')));
      await tester.pumpAndSettle();

      expect(find.text(guard), findsOneWidget);
      expect(client.callsFor('echo.upsert'), isEmpty);
    });

    testWidgets('character only, empty content', (tester) async {
      final client = await _pump(tester);
      await tester.enterText(
        find.byKey(const Key('memory-character-scope')),
        'char-1',
      );
      await tester.pump(const Duration(milliseconds: 350));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('memory-chip-add')));
      await tester.pumpAndSettle();

      expect(find.text(guard), findsOneWidget);
      expect(client.callsFor('echo.upsert'), isEmpty);
    });

    testWidgets('chip text only, empty character', (tester) async {
      final client = await _pump(tester);
      await tester.enterText(
        find.byKey(const Key('memory-chip-text')),
        'paper boats',
      );
      await tester.tap(find.byKey(const Key('memory-chip-add')));
      await tester.pumpAndSettle();

      expect(find.text(guard), findsOneWidget);
      expect(client.callsFor('echo.upsert'), isEmpty);
    });

    testWidgets('whitespace-only chip text is trimmed and rejected', (tester) async {
      final client = await _pump(tester);
      await tester.enterText(
        find.byKey(const Key('memory-character-scope')),
        'char-1',
      );
      await tester.pump(const Duration(milliseconds: 350));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byKey(const Key('memory-chip-text')),
        '   ',
      );
      await tester.tap(find.byKey(const Key('memory-chip-add')));
      await tester.pumpAndSettle();

      expect(find.text(guard), findsOneWidget);
      expect(client.callsFor('echo.upsert'), isEmpty);
    });

    testWidgets('valid input + daemon error shows exact message', (tester) async {
      final client = _MemoryFake()
        ..failWith['echo.upsert'] = 'chip write refused w288';
      await _pump(tester, client: client);
      await tester.enterText(
        find.byKey(const Key('memory-character-scope')),
        'char-1',
      );
      await tester.pump(const Duration(milliseconds: 350));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byKey(const Key('memory-chip-text')),
        'paper boats',
      );
      await tester.tap(find.byKey(const Key('memory-chip-add')));
      await tester.pumpAndSettle();

      expect(client.callsFor('echo.upsert'), hasLength(1));
      expect(client.callsFor('echo.upsert').single.payload?['character_id'],
          'char-1');
      expect(find.text('chip write refused w288'), findsOneWidget);
    });
  });

  testWidgets('summary save with empty content is rejected before RPC', (tester) async {
    final client = await _pump(tester);
    await tester.enterText(
      find.byKey(const Key('memory-summary-day')),
      '2026-12-02',
    );
    await tester.tap(find.byKey(const Key('memory-summary-save')));
    await tester.pumpAndSettle();

    expect(
      find.text('Enter a summary and a day in YYYY-MM-DD format.'),
      findsOneWidget,
    );
    expect(client.callsFor('stmm.upsert'), isEmpty);
  });

  testWidgets('append with whitespace-only content is a silent no-op', (tester) async {
    final client = await _pump(tester);
    final appendField = find.byWidgetPredicate(
      (w) =>
          w is TextField &&
          w.decoration?.labelText == 'New journal entry',
    );
    expect(appendField, findsOneWidget);
    await tester.enterText(appendField, '   ');
    await tester.tap(find.widgetWithText(FilledButton, 'Append journal entry'));
    await tester.pumpAndSettle();

    expect(client.callsFor('journal.append'), isEmpty);
    expect(find.textContaining('added'), findsNothing);
    expect(find.text('entry alpha'), findsOneWidget);
    expect(find.text('entry beta'), findsOneWidget);
  });

  group('retrieval search', () {
    testWidgets('success records the query and shows results', (tester) async {
      final client = await _pump(tester);
      await tester.enterText(
        find.byKey(const Key('memory-retrieval-search')),
        'lantern',
      );
      await tester.tap(find.byKey(const Key('memory-retrieval-search-button')));
      await tester.pumpAndSettle();

      expect(client.callsFor('retrieval.search').single.payload,
          <String, dynamic>{'query': 'lantern', 'limit': 20});
      expect(find.text('Retrieval search complete'), findsOneWidget);
      expect(find.text('retrieved alpha for lantern'), findsOneWidget);
    });

    testWidgets('DaemonClientException shows exact message, no results', (tester) async {
      final client = _MemoryFake()
        ..failWith['retrieval.search'] = 'retrieval offline w288';
      await _pump(tester, client: client);
      await tester.enterText(
        find.byKey(const Key('memory-retrieval-search')),
        'lantern',
      );
      await tester.tap(find.byKey(const Key('memory-retrieval-search-button')));
      await tester.pumpAndSettle();

      expect(client.callsFor('retrieval.search').single.payload,
          <String, dynamic>{'query': 'lantern', 'limit': 20});
      expect(find.text('retrieval offline w288'), findsOneWidget);
      expect(find.text('No retrieved memories'), findsOneWidget);
    });
  });

  group('initial load failure states', () {
    testWidgets('vault.status DaemonClientException shows exact message', (tester) async {
      final client = _MemoryFake()
        ..failWith['vault.status'] = 'vault down w288';
      await _pump(tester, client: client);

      expect(client.callsFor('vault.status'), hasLength(1));
      expect(find.text('vault down w288'), findsOneWidget);
      expect(find.text('No journal entries'), findsOneWidget);
      expect(find.text('entry alpha'), findsNothing);
    });

    testWidgets('null vault payload shows vault.status failed and stops', (tester) async {
      final client = _MemoryFake()..vaultNull = true;
      await _pump(tester, client: client);

      expect(find.text('vault.status failed'), findsOneWidget);
      // Early return: none of the later load reads were issued.
      expect(client.callsFor('stmm.list'), isEmpty);
      expect(client.callsFor('journal.search'), isEmpty);
      expect(find.text('No journal entries'), findsOneWidget);
    });
  });
}
