import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/memory/memory_screen.dart';

import 'support/fakes.dart';

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);

void main() {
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
}
