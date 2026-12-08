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
}
