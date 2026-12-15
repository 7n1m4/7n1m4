import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/memory/memory_screen.dart';

import 'support/fakes.dart';

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);

class _ScopedMemoryClient extends FakeChatClient {
  final heldJournal = Completer<RpcReply>();
  final scopes = <String>[];

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    final character = payload?['character_id'] as String? ?? '';
    switch (action) {
      case 'vault.status':
        return _ok(action, <String, dynamic>{'stats': <String, dynamic>{}});
      case 'stmm.list':
        return _ok(action, <String, dynamic>{'summaries': []});
      case 'journal.search':
        scopes.add('journal:$character');
        if (character == 'A') return heldJournal.future;
        return _ok(action, <String, dynamic>{
          'entries': <Map<String, dynamic>>[{'content': 'entry $character'}],
        });
      case 'retrieval.status':
        return _ok(action, <String, dynamic>{'available': false});
      case 'event_log.recent':
        return _ok(action, <String, dynamic>{'events': []});
      case 'echo.list':
        scopes.add('echo:$character');
        return _ok(action, <String, dynamic>{
          'chips': <Map<String, dynamic>>[
            {
              'id': 'chip-1',
              'character_id': character,
              'chip_json': '{"content":"chip $character","type":"mood"}',
            },
          ],
        });
      default:
        return _ok(action, <String, dynamic>{});
    }
  }
}

void main() {
  testWidgets('changing scope during journal search keeps chips and entries together', (
    tester,
  ) async {
    final client = _ScopedMemoryClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(MaterialApp(home: MemoryScreen(client: client)));
    await tester.pumpAndSettle();
    final scope = find.byKey(const Key('memory-character-scope'));
    await tester.enterText(scope, 'A');
    final refresh = tester.widget<RefreshIndicator>(find.byType(RefreshIndicator));
    final pending = refresh.onRefresh();
    await tester.pump();
    expect(client.scopes.last, 'journal:A');
    await tester.enterText(scope, 'B');
    await tester.pump(const Duration(milliseconds: 300));
    client.heldJournal.complete(_ok('journal.search', <String, dynamic>{
      'entries': <Map<String, dynamic>>[{'content': 'entry A'}],
    }));
    await pending;
    await tester.pumpAndSettle();
    expect(client.scopes, containsAllInOrder(['journal:A', 'echo:A', 'journal:B', 'echo:B']));
    expect(find.text('chip B'), findsOneWidget);
    expect(find.text('entry B'), findsOneWidget);
    expect(find.text('entry A'), findsNothing);
  });

  testWidgets('repeated scope changes discard stale A search for latest C', (
    tester,
  ) async {
    final client = _ScopedMemoryClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(MaterialApp(home: MemoryScreen(client: client)));
    await tester.pumpAndSettle();
    final scope = find.byKey(const Key('memory-character-scope'));
    await tester.enterText(scope, 'A');
    final refresh = tester.widget<RefreshIndicator>(find.byType(RefreshIndicator));
    final pending = refresh.onRefresh();
    await tester.pump();
    expect(client.scopes.last, 'journal:A');
    await tester.enterText(scope, 'B');
    await tester.pump(const Duration(milliseconds: 350));
    await tester.enterText(scope, 'C');
    await tester.pump(const Duration(milliseconds: 350));
    client.heldJournal.complete(_ok('journal.search', <String, dynamic>{
      'entries': <Map<String, dynamic>>[{'content': 'entry A'}],
    }));
    await pending;
    await tester.pumpAndSettle();
    expect(find.text('chip C'), findsOneWidget);
    expect(find.text('entry C'), findsOneWidget);
    expect(find.text('entry A'), findsNothing);
    expect(find.text('entry B'), findsNothing);
    expect(find.text('chip A'), findsNothing);
    expect(find.text('chip B'), findsNothing);
  });

  testWidgets('stale A journal error stays hidden during B debounce gap', (
    tester,
  ) async {
    final client = _ScopedMemoryClient();
    addTearDown(client.dispose);
    await tester.pumpWidget(MaterialApp(home: MemoryScreen(client: client)));
    await tester.pumpAndSettle();
    final scope = find.byKey(const Key('memory-character-scope'));
    await tester.enterText(scope, 'A');
    final refresh = tester.widget<RefreshIndicator>(find.byType(RefreshIndicator));
    final pending = refresh.onRefresh();
    await tester.pump();
    expect(client.scopes.last, 'journal:A');
    await tester.enterText(scope, 'B');
    client.heldJournal.complete(const RpcReply(
      action: 'journal.search',
      ok: false,
      error: RpcError(code: 'stale_a', message: 'stale A journal error'),
    ));
    await pending;
    await tester.pump();
    expect(find.textContaining('stale A journal error'), findsNothing);
    expect(find.text('entry A'), findsNothing);
    expect(find.text('chip A'), findsNothing);
    expect(find.text('entry B'), findsNothing);
    expect(find.text('chip B'), findsNothing);
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pumpAndSettle();
    expect(find.text('entry B'), findsOneWidget);
    expect(find.text('chip B'), findsOneWidget);
    expect(find.text('entry A'), findsNothing);
    expect(find.text('chip A'), findsNothing);
    expect(find.textContaining('stale A journal error'), findsNothing);
  });

  testWidgets('stmm rebuild today invokes client and shows status', (tester) async {
    final client = FakeChatClient();
    client.onCall = (action, _) {
      if (action == 'vault.status') return _ok(action, <String, dynamic>{'stats': <String, dynamic>{}});
      if (action == 'stmm.list') return _ok(action, <String, dynamic>{'summaries': <Map<String, dynamic>>[]});
      if (action == 'journal.search') return _ok(action, <String, dynamic>{'entries': <Map<String, dynamic>>[]});
      if (action == 'retrieval.status') return _ok(action, <String, dynamic>{'available': false});
      if (action == 'settings.get') return _ok(action, <String, dynamic>{'settings': <String, dynamic>{'remoteSyncEnabled': false}});
      if (action == 'event_log.recent') return _ok(action, <String, dynamic>{'events': <Map<String, dynamic>>[]});
      if (action == 'stmm.rebuild_today') return _ok(action, <String, dynamic>{'created': 1, 'updated': 0, 'skipped': 0, 'pruned': 0});
      if (action == 'stmm.ensure_yesterday') return _ok(action, <String, dynamic>{'created': true});
      return _ok(action, <String, dynamic>{});
    };
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: MemoryScreen(client: client))));
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const Key('stmm-rebuild-today')));
    await tester.pumpAndSettle();
    expect(find.textContaining('Short-term memory rebuilt today'), findsOneWidget);
  });

  testWidgets('stmm ensure yesterday invokes client and shows status', (tester) async {
    final client = FakeChatClient();
    client.onCall = (action, _) {
      if (action == 'vault.status') return _ok(action, <String, dynamic>{'stats': <String, dynamic>{}});
      if (action == 'stmm.list') return _ok(action, <String, dynamic>{'summaries': <Map<String, dynamic>>[]});
      if (action == 'journal.search') return _ok(action, <String, dynamic>{'entries': <Map<String, dynamic>>[]});
      if (action == 'retrieval.status') return _ok(action, <String, dynamic>{'available': false});
      if (action == 'settings.get') return _ok(action, <String, dynamic>{'settings': <String, dynamic>{'remoteSyncEnabled': false}});
      if (action == 'event_log.recent') return _ok(action, <String, dynamic>{'events': <Map<String, dynamic>>[]});
      if (action == 'stmm.rebuild_today') return _ok(action, <String, dynamic>{'created': 0, 'updated': 0, 'skipped': 0, 'pruned': 0});
      if (action == 'stmm.ensure_yesterday') return _ok(action, <String, dynamic>{'created': true});
      return _ok(action, <String, dynamic>{});
    };
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: MemoryScreen(client: client))));
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const Key('stmm-ensure-yesterday')));
    await tester.pumpAndSettle();
    expect(find.textContaining('Created yesterday summary'), findsOneWidget);
  });

  testWidgets('echo chips list, manual create and delete round-trip', (
    tester,
  ) async {
    final client = FakeChatClient();
    var chips = <Map<String, dynamic>>[
      <String, dynamic>{
        'id': 'chip-1',
        'character_id': 'char-1',
        'chip_json': '{"content":"lantern glow","type":"mood"}',
      },
    ];
    final calls = <(String, Map<String, dynamic>?)>[];
    client.onCall = (action, payload) {
      calls.add((action, payload));
      if (action == 'vault.status') {
        return _ok(action, <String, dynamic>{'stats': <String, dynamic>{}});
      }
      if (action == 'stmm.list') {
        return _ok(action, <String, dynamic>{
          'summaries': <Map<String, dynamic>>[],
        });
      }
      if (action == 'journal.search') {
        return _ok(action, <String, dynamic>{
          'entries': <Map<String, dynamic>>[],
        });
      }
      if (action == 'retrieval.status') {
        return _ok(action, <String, dynamic>{'available': false});
      }
      if (action == 'settings.get') {
        return _ok(action, <String, dynamic>{
          'settings': <String, dynamic>{'remoteSyncEnabled': false},
        });
      }
      if (action == 'event_log.recent') {
        return _ok(action, <String, dynamic>{
          'events': <Map<String, dynamic>>[],
        });
      }
      if (action == 'echo.list') {
        return _ok(action, <String, dynamic>{'chips': chips});
      }
      if (action == 'echo.upsert') {
        chips = <Map<String, dynamic>>[
          <String, dynamic>{
            'id': payload?['id'],
            'character_id': payload?['character_id'],
            'chip_json': payload?['chip_json'],
          },
          ...chips,
        ];
        return _ok(action, <String, dynamic>{'ok': true});
      }
      if (action == 'echo.delete') {
        chips = chips
            .where((c) => c['id'] != payload?['id'])
            .toList(growable: false);
        return _ok(action, <String, dynamic>{'ok': true});
      }
      return _ok(action, <String, dynamic>{});
    };
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: MemoryScreen(client: client)),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('lantern glow'), findsOneWidget);
    expect(find.text('mood'), findsWidgets);

    await tester.ensureVisible(find.byKey(const Key('memory-chip-text')));
    await tester.pumpAndSettle();
    await tester.enterText(
      find.byKey(const Key('memory-character-scope')),
      'char-1',
    );
    await tester.enterText(
      find.byKey(const Key('memory-chip-text')),
      'paper boats',
    );
    await tester.ensureVisible(find.byKey(const Key('memory-chip-add')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('memory-chip-add')));
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.textContaining('Echo chip added'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Echo chip added'), findsOneWidget);
    expect(find.text('paper boats'), findsOneWidget);
    final upsert = calls.where((c) => c.$1 == 'echo.upsert').single;
    expect(upsert.$2?['character_id'], 'char-1');
    expect(upsert.$2?['chip_json'], contains('"content":"paper boats"'));
    expect(upsert.$2?['chip_json'], contains('"type":"mood"'));

    await tester.ensureVisible(
      find.byKey(const Key('memory-chip-delete')).first,
    );
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('memory-chip-delete')).first);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(
      calls.where((c) => c.$1 == 'echo.delete').single.$2?['id'],
      isNotNull,
    );
    expect(find.text('paper boats'), findsNothing);
    expect(find.text('lantern glow'), findsOneWidget);
  });

  testWidgets('empty search after scoped search restores scoped entries', (
    tester,
  ) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    final searches = <Map<String, dynamic>?>[];
    client.onCall = (action, payload) {
      if (action == 'vault.status') {
        return _ok(action, <String, dynamic>{
          'stats': <String, dynamic>{},
        });
      }
      if (action == 'stmm.list') {
        return _ok(action, <String, dynamic>{
          'summaries': <Map<String, dynamic>>[],
        });
      }
      if (action == 'journal.search') {
        searches.add(payload);
        final query = payload?['query'];
        final character = payload?['character_id'];
        final String content;
        if (query == 'lantern' && character == 'A') {
          content = 'scoped lantern';
        } else if (character == 'A') {
          content = 'scoped all';
        } else {
          content = 'unscoped entry';
        }
        return _ok(action, <String, dynamic>{
          'entries': <Map<String, dynamic>>[
            {'content': content},
          ],
        });
      }
      if (action == 'retrieval.status') {
        return _ok(action, <String, dynamic>{'available': false});
      }
      if (action == 'settings.get') {
        return _ok(action, <String, dynamic>{
          'settings': <String, dynamic>{'remoteSyncEnabled': false},
        });
      }
      if (action == 'event_log.recent') {
        return _ok(action, <String, dynamic>{
          'events': <Map<String, dynamic>>[],
        });
      }
      if (action == 'echo.list') {
        return _ok(action, <String, dynamic>{
          'chips': <Map<String, dynamic>>[],
        });
      }
      return _ok(action, <String, dynamic>{});
    };
    await tester.pumpWidget(
      MaterialApp(home: Scaffold(body: MemoryScreen(client: client))),
    );
    await tester.pumpAndSettle();
    expect(find.text('unscoped entry'), findsOneWidget);

    final scope = find.byKey(const Key('memory-character-scope'));
    await tester.ensureVisible(scope);
    await tester.pumpAndSettle();
    await tester.enterText(scope, 'A');
    await tester.pump(const Duration(milliseconds: 350));
    await tester.pumpAndSettle();
    expect(find.text('scoped all'), findsOneWidget);

    final search = find.byKey(const Key('memory-search'));
    await tester.ensureVisible(search);
    await tester.pumpAndSettle();
    await tester.enterText(search, 'lantern');
    await tester.pump(const Duration(milliseconds: 350));
    await tester.pumpAndSettle();
    expect(find.text('scoped lantern'), findsOneWidget);
    expect(find.text('scoped all'), findsNothing);
    expect(find.text('Search complete'), findsOneWidget);

    await tester.enterText(search, '');
    await tester.pump(const Duration(milliseconds: 350));
    await tester.pumpAndSettle();
    expect(find.text('scoped all'), findsOneWidget);
    expect(find.text('scoped lantern'), findsNothing);
    expect(find.text('Search complete'), findsOneWidget);
    expect(searches.last?['query'], '');
    expect(searches.last?['character_id'], 'A');
    expect(searches.last?.containsKey('universe_id'), isFalse);
  });
}
