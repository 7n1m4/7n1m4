// SPDX-License-Identifier: MIT

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/settings/memory_signals_screen.dart';

import '../support/fakes.dart';

const String _secret = '/home/user/.config/anima/token=abc123?key=secret';
const String _transportError =
    'Could not reach the daemon. Check the host and port, then retry.';

Map<String, dynamic> _card({String threshold = 'balanced', bool enabled = false}) =>
    <String, dynamic>{
      'id': 'card-1',
      'name': 'Test Card',
      'extensions': <String, dynamic>{
        'airi': <String, dynamic>{
          'dreamState': <String, dynamic>{
            'enabled': enabled,
            'journalingThreshold': threshold,
            'maxSessionsPerDay': 4,
            'sessionTimeoutMinutes': 60,
            'minConversationTurns': 4,
            'strictAfkGating': true,
          },
        },
      },
    };

Map<String, dynamic> _dreamStateOf(Map<String, dynamic> document) =>
    (((document['extensions'] as Map<String, dynamic>)['airi']
            as Map<String, dynamic>)['dreamState']
        as Map<String, dynamic>);

/// FakeChatClient with direct settingsGet/cardsGet seams: FakeChatClient's
/// onCall-driven settingsGet swallows handler throws, so a load failure must
/// be raised from the overridden getters. cards.update still flows through
/// call() so the written document is captured exactly as on the wire.
class _Client extends FakeChatClient {
  _Client({
    this.activeCardId = 'card-1',
    this.failSettings = false,
    this.failCardsGet = false,
    this.failRefreshOnce = false,
    Map<String, dynamic>? card,
  }) : serverCard = card ?? _card();

  final String activeCardId;
  final bool failSettings;
  final bool failCardsGet;
  final bool failRefreshOnce;

  Map<String, dynamic>? serverCard;
  int cardsGetCalls = 0;
  int cardsUpdateCalls = 0;
  String? writtenId;
  Map<String, dynamic>? writtenDocument;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (failSettings) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: _secret,
      );
    }
    return activeCardId.isEmpty
        ? const <String, dynamic>{}
        : <String, dynamic>{'activeCardId': activeCardId};
  }

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async {
    cardsGetCalls++;
    if (failCardsGet) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: _secret,
      );
    }
    // #1 initial load, #2 pre-save re-read, #3 post-save refresh (fails once).
    if (failRefreshOnce && cardsGetCalls == 3) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.transport,
        message: _secret,
      );
    }
    return serverCard;
  }

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (action == 'cards.update') {
      cardsUpdateCalls++;
      writtenId = payload?['id'] as String?;
      writtenDocument = Map<String, dynamic>.from(
        payload?['document'] as Map<String, dynamic>? ??
            const <String, dynamic>{},
      );
      serverCard = writtenDocument;
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{'id': writtenId, 'updated': true},
      );
    }
    throw StateError('unexpected action $action');
  }
}

Future<_Client> _pump(WidgetTester tester, _Client client) async {
  addTearDown(client.dispose);
  await tester.pumpWidget(MaterialApp(
    home: Scaffold(body: MemorySignalsScreen(client: client)),
  ));
  await tester.pumpAndSettle();
  return client;
}

void main() {
  testWidgets('settings load failure shows sanitized error, no controls',
      (tester) async {
    final client = await _pump(tester, _Client(failSettings: true));

    final error = tester.widget<Text>(
      find.byKey(const Key('dream-save-error')),
    );
    expect(error.data, _transportError);
    expect(find.textContaining(_secret), findsNothing);
    expect(find.text('No active card selected.'), findsOneWidget);
    expect(find.byKey(const Key('dream-state-enabled')), findsNothing);
    expect(find.byKey(const Key('dream-max-sessions')), findsNothing);
    expect(client.cardsGetCalls, 0);
    expect(client.cardsUpdateCalls, 0);
  });

  testWidgets('cards.get load failure shows sanitized error', (tester) async {
    final client = await _pump(tester, _Client(failCardsGet: true));

    expect(find.byKey(const Key('dream-save-error')), findsOneWidget);
    expect(find.text(_transportError), findsOneWidget);
    expect(find.textContaining(_secret), findsNothing);
    expect(find.byKey(const Key('dream-state-enabled')), findsNothing);
    expect(client.cardsGetCalls, 1);
    expect(client.cardsUpdateCalls, 0);
  });

  testWidgets('empty activeCardId renders placeholder and never patches',
      (tester) async {
    final client = await _pump(tester, _Client(activeCardId: ''));

    expect(find.text('No active card selected.'), findsOneWidget);
    expect(find.byKey(const Key('dream-save-error')), findsNothing);
    expect(find.byKey(const Key('dream-state-enabled')), findsNothing);
    expect(find.byKey(const Key('dream-journaling-threshold-balanced')),
        findsNothing);
    expect(client.cardsGetCalls, 0);
    expect(client.cardsUpdateCalls, 0);

    // Unmounting with no card must not flush any patch or throw.
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpAndSettle();
    expect(client.cardsUpdateCalls, 0);
  });

  testWidgets('missing card renders Card not found and never patches',
      (tester) async {
    final client = _Client()..serverCard = null;
    await _pump(tester, client);

    expect(find.text('Card not found.'), findsOneWidget);
    expect(find.byKey(const Key('dream-save-error')), findsNothing);
    expect(find.byKey(const Key('dream-state-enabled')), findsNothing);
    expect(client.cardsGetCalls, 1);
    expect(client.cardsUpdateCalls, 0);

    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpAndSettle();
    expect(client.cardsUpdateCalls, 0);
  });

  testWidgets('submitted numeric field flushes clamped patch immediately',
      (tester) async {
    final client = await _pump(tester, _Client());

    await tester.enterText(find.byKey(const Key('dream-max-sessions')), '999');
    // Submit before the 150ms debounce elapses: onFieldSubmitted must flush.
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();

    expect(client.cardsUpdateCalls, 1);
    expect(client.writtenId, 'card-1');
    expect(client.writtenDocument, isNotNull);
    expect(_dreamStateOf(client.writtenDocument!)['maxSessionsPerDay'], 24,
        reason: '999 clamps to the field maximum of 24');
    expect(find.text('Dream state updated.'), findsOneWidget);
    expect(
      find.byKey(const Key('dream-save-status')),
      findsOneWidget,
    );
    final field = tester.widget<TextFormField>(
      find.byKey(const Key('dream-max-sessions')),
    );
    expect(field.controller!.text, '24');
  });

  testWidgets('minimal threshold maps to minimal and can select lush',
      (tester) async {
    final client =
        await _pump(tester, _Client(card: _card(threshold: 'minimal')));

    expect(
      find.byKey(const ValueKey<String>('dream-journaling-threshold-minimal')),
      findsOneWidget,
    );
    expect(find.text('Minimal — tags only'), findsOneWidget);

    await tester.tap(
      find.byKey(const ValueKey<String>('dream-journaling-threshold-minimal')),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Lush — most sessions').last);
    await tester.pumpAndSettle();

    expect(client.cardsUpdateCalls, 1);
    expect(
      _dreamStateOf(client.writtenDocument!)['journalingThreshold'],
      'lush',
    );
    expect(
      find.byKey(const ValueKey<String>('dream-journaling-threshold-lush')),
      findsOneWidget,
    );
  });

  testWidgets('lush threshold maps to lush and can select minimal',
      (tester) async {
    final client =
        await _pump(tester, _Client(card: _card(threshold: 'lush')));

    expect(
      find.byKey(const ValueKey<String>('dream-journaling-threshold-lush')),
      findsOneWidget,
    );
    expect(find.text('Lush — most sessions'), findsOneWidget);

    await tester.tap(
      find.byKey(const ValueKey<String>('dream-journaling-threshold-lush')),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Minimal — tags only').last);
    await tester.pumpAndSettle();

    expect(client.cardsUpdateCalls, 1);
    expect(
      _dreamStateOf(client.writtenDocument!)['journalingThreshold'],
      'minimal',
    );
    expect(
      find.byKey(
          const ValueKey<String>('dream-journaling-threshold-minimal')),
      findsOneWidget,
    );
  });

  testWidgets('unknown threshold defaults to balanced selector',
      (tester) async {
    await _pump(tester, _Client(card: _card(threshold: 'dense')));

    expect(
      find.byKey(
          const ValueKey<String>('dream-journaling-threshold-balanced')),
      findsOneWidget,
    );
    expect(find.text('Balanced — significant moments'), findsOneWidget);
  });

  testWidgets('toggle save invokes cards.update and shows confirmation',
      (tester) async {
    final client = await _pump(tester, _Client());

    final toggle = find.byKey(const Key('dream-state-enabled'));
    await tester.tap(find.descendant(of: toggle, matching: find.byType(Switch)));
    await tester.pumpAndSettle();

    expect(client.cardsUpdateCalls, 1);
    expect(client.writtenId, 'card-1');
    expect(_dreamStateOf(client.writtenDocument!)['enabled'], isTrue);
    final status = tester.widget<Text>(
      find.byKey(const Key('dream-save-status')),
    );
    expect(status.data, 'Dream state updated.');
    expect(find.byKey(const Key('dream-save-error')), findsNothing);
    expect(find.byKey(const Key('dream-sync-warning')), findsNothing);
  });

  testWidgets('sync-warning Retry reloads and clears the warning',
      (tester) async {
    final client = await _pump(tester, _Client(failRefreshOnce: true));

    final toggle = find.byKey(const Key('dream-state-enabled'));
    await tester.tap(find.descendant(of: toggle, matching: find.byType(Switch)));
    await tester.pumpAndSettle();

    // Save succeeded, refresh (#3) failed: warning + Retry, no save error.
    expect(client.cardsUpdateCalls, 1);
    expect(client.cardsGetCalls, 3);
    expect(find.byKey(const Key('dream-sync-warning')), findsOneWidget);
    expect(
      find.text('Saved, but could not refresh latest settings'),
      findsOneWidget,
    );
    expect(find.byKey(const Key('dream-save-error')), findsNothing);
    expect(find.text('Dream state updated.'), findsOneWidget);

    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();

    expect(client.cardsGetCalls, 4,
        reason: 'Retry re-reads the saved card via cards.get');
    expect(client.cardsUpdateCalls, 1,
        reason: 'Retry refreshes only; it does not re-save');
    expect(find.byKey(const Key('dream-sync-warning')), findsNothing);
    expect(find.text('Dream state updated.'), findsOneWidget);
    final switchWidget = tester.widget<Switch>(
      find.descendant(of: toggle, matching: find.byType(Switch)),
    );
    expect(switchWidget.value, isTrue);
    expect(switchWidget.onChanged, isNotNull);
  });
}
