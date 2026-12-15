// SPDX-License-Identifier: GPL-3.0-or-later

// Card metadata (liked/bookmarked) and CRUD are now wired in Flutter. These
// tests drive the production cards screen and the real DaemonClient wrappers
// (through `call`, which every typed wrapper uses) so they fail if either
// surface disappears.

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/cards/cards_screen.dart';

import 'support/fakes.dart';

class _RecordingCardsClient extends FakeChatClient {
  final List<({String action, Map<String, dynamic>? payload})> calls =
      <({String action, Map<String, dynamic>? payload})>[];
  bool liked = false;
  bool bookmarked = false;
  bool setFails = false;
  final pendingSets = <String, Completer<RpcReply>>{};
  final pendingMetadata = <String, Completer<RpcReply>>{};

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action: action, payload: payload));
    if (action == 'cards.list' || action == 'cards.get') {
      final rawId = payload?['id'];
      final id = action == 'cards.get' && rawId is String ? rawId : null;
      final card = id == 'card-2'
          ? <String, dynamic>{'id': 'card-2', 'name': 'Card Two'}
          : <String, dynamic>{'id': 'card-1', 'name': 'Card One'};
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          if (action == 'cards.list')
            'cards': <Map<String, dynamic>>[
              <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
              if (pendingSets.isNotEmpty || pendingMetadata.isNotEmpty)
                <String, dynamic>{'id': 'card-2', 'name': 'Card Two'},
            ]
          else
            'card': card,
        },
      );
    }
    if (action == 'cards.metadata' || action == 'cards.metadata.set') {
      if (action == 'cards.metadata') {
        final pending = pendingMetadata[payload?['id']];
        if (pending != null) return pending.future;
      }
      if (action == 'cards.metadata.set') {
        final pending = pendingSets[payload?['id']];
        if (pending != null) return pending.future;
        if (setFails) {
          return const RpcReply(
            action: 'cards.metadata.set',
            ok: false,
            error: RpcError(code: 'actions_disabled', message: 'actions off'),
          );
        }
        liked = payload?['liked'] == true;
        bookmarked = payload?['bookmarked'] == true;
      }
      return RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'id': payload?['id'] as String? ?? 'card-1',
          if (payload?['id'] == 'card-2') ...<String, dynamic>{
            'liked': false,
            'bookmarked': false,
          } else ...<String, dynamic>{
            'liked': liked,
            'bookmarked': bookmarked,
          },
        },
      );
    }
    return RpcReply(action: action, ok: true, data: <String, dynamic>{});
  }
}

Future<_RecordingCardsClient> _pump(tester) async {
  final client = _RecordingCardsClient();
  addTearDown(client.dispose);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(body: CardsScreen(client: client)),
    ),
  );
  await tester.pump();
  return client;
}

Future<void> _openCard(tester) async {
  await tester.drag(find.byType(ListView), const Offset(0, -300));
  await tester.pump();
  await tester.ensureVisible(find.widgetWithText(ListTile, 'Card One'));
  await tester.pumpAndSettle();
  await tester.tap(find.widgetWithText(ListTile, 'Card One'));
  await tester.pumpAndSettle();
  await tester.drag(find.byType(ListView), const Offset(0, -4000));
  await tester.pump();
  await tester.ensureVisible(find.widgetWithText(CheckboxListTile, 'Liked'));
  await tester.pumpAndSettle();
}

Future<void> _toggle(tester, String label) async {
  await tester.ensureVisible(find.widgetWithText(CheckboxListTile, label));
  await tester.pumpAndSettle();
  await tester.tap(find.widgetWithText(CheckboxListTile, label));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('card detail reads metadata through the real client wrapper', (
    tester,
  ) async {
    final client = await _pump(tester);

    await _openCard(tester);

    final read = client.calls
        .where((c) => c.action == 'cards.metadata')
        .toList();
    expect(read, hasLength(1));
    expect(read.single.payload, <String, dynamic>{'id': 'card-1'});
    expect(find.widgetWithText(CheckboxListTile, 'Liked'), findsOneWidget);
    expect(find.widgetWithText(CheckboxListTile, 'Bookmarked'), findsOneWidget);
  });

  testWidgets('toggling liked writes explicit liked + bookmarked flags', (
    tester,
  ) async {
    final client = await _pump(tester);
    await _openCard(tester);

    await _toggle(tester, 'Liked');

    final setCall = client.calls.firstWhere(
      (c) => c.action == 'cards.metadata.set',
    );
    expect(setCall.payload, <String, dynamic>{
      'id': 'card-1',
      'liked': true,
      'bookmarked': false,
    });
    expect(
      tester
          .widget<CheckboxListTile>(
            find.widgetWithText(CheckboxListTile, 'Liked'),
          )
          .value,
      isTrue,
    );
  });

  testWidgets('toggling bookmark writes the current liked flag', (tester) async {
    final client = await _pump(tester);
    await _openCard(tester);
    await _toggle(tester, 'Liked');

    await _toggle(tester, 'Bookmarked');

    final setCalls =
        client.calls.where((c) => c.action == 'cards.metadata.set').toList();
    expect(setCalls.last.payload, <String, dynamic>{
      'id': 'card-1',
      'liked': true,
      'bookmarked': true,
    });
  });

  testWidgets('cards.metadata.set failure surfaces the error and keeps state',
      (tester) async {
    final client = await _pump(tester);
    client.setFails = true;
    await _openCard(tester);

    await _toggle(tester, 'Liked');

    await tester.drag(find.byType(ListView), const Offset(0, 4000));
    await tester.pump();
    await tester.ensureVisible(find.text('actions off'));
    await tester.pumpAndSettle();
    expect(find.text('actions off'), findsOneWidget);
    await tester.drag(find.byType(ListView), const Offset(0, -4000));
    await tester.pump();
    await tester.ensureVisible(find.widgetWithText(CheckboxListTile, 'Liked'));
    await tester.pumpAndSettle();
    expect(
      tester
          .widget<CheckboxListTile>(
            find.widgetWithText(CheckboxListTile, 'Liked'),
          )
          .value,
      isFalse,
    );
  });

  Future<_RecordingCardsClient> switchDuringLike(WidgetTester tester) async {
    await tester.binding.setSurfaceSize(const Size(800, 3200));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    final client = _RecordingCardsClient();
    client.pendingSets['card-1'] = Completer<RpcReply>();
    addTearDown(client.dispose);
    await tester.pumpWidget(MaterialApp(home: CardsScreen(client: client)));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(ListTile, 'Card One'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(CheckboxListTile, 'Liked'));
    await tester.pump();
    expect(client.calls.last.action, 'cards.metadata.set');
    await tester.tap(find.widgetWithText(ListTile, 'Card Two'));
    await tester.pumpAndSettle();
    expect(
      tester
          .widget<CheckboxListTile>(
            find.widgetWithText(CheckboxListTile, 'Liked'),
          )
          .value,
      isFalse,
    );
    expect(find.byKey(const ValueKey('card-detail-card-2')), findsOneWidget);
    return client;
  }

  testWidgets(
      'pending like for first card does not affect second card selected '
      'before completion', (tester) async {
    final client = await switchDuringLike(tester);
    client.pendingSets['card-1']!.complete(const RpcReply(
      action: 'cards.metadata.set',
      ok: true,
      data: {'id': 'card-1', 'liked': true, 'bookmarked': false},
    ));
    await tester.pumpAndSettle();

    expect(
      client.calls
          .where((c) => c.action == 'cards.metadata.set')
          .map((c) => c.payload),
      <dynamic>[
        <String, dynamic>{'id': 'card-1', 'liked': true, 'bookmarked': false},
      ],
    );
    // Completion still targeted card-1, so card-2's Liked stays false.
    expect(
      tester
          .widget<CheckboxListTile>(
            find.widgetWithText(CheckboxListTile, 'Liked'),
          )
          .value,
      isFalse,
    );
  });

  testWidgets('late like failure leaves the second card busy until its own save',
      (tester) async {
    final client = await switchDuringLike(tester);
    final bookmark = find.widgetWithText(CheckboxListTile, 'Bookmarked');
    expect(tester.widget<CheckboxListTile>(bookmark).enabled, isTrue);
    final second = Completer<RpcReply>();
    client.pendingSets['card-2'] = second;
    await tester.tap(bookmark);
    await tester.pump();
    expect(client.calls.last.payload, {
      'id': 'card-2', 'liked': false, 'bookmarked': true,
    });
    client.pendingSets['card-1']!.complete(const RpcReply(
      action: 'cards.metadata.set',
      ok: false,
      error: RpcError(code: 'actions_disabled', message: 'first card failed'),
    ));
    await tester.pumpAndSettle();
    expect(find.text('first card failed'), findsNothing);
    expect(tester.widget<CheckboxListTile>(bookmark).enabled, isFalse);
    second.complete(const RpcReply(
      action: 'cards.metadata.set',
      ok: true,
      data: {'id': 'card-2', 'liked': false, 'bookmarked': true},
    ));
    await tester.pumpAndSettle();
    expect(tester.widget<CheckboxListTile>(bookmark).enabled, isTrue);
    expect(tester.widget<CheckboxListTile>(bookmark).value, isTrue);
  });

  testWidgets(
      'selection is unavailable while metadata read is pending, then next '
      'card opens clean', (tester) async {
    await tester.binding.setSurfaceSize(const Size(800, 3200));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    final client = _RecordingCardsClient();
    client.pendingMetadata['card-1'] = Completer<RpcReply>();
    addTearDown(client.dispose);
    await tester.pumpWidget(
      MaterialApp(home: Scaffold(body: CardsScreen(client: client))),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(ListTile, 'Card One'));
    await tester.pump();
    expect(
      client.calls.where((c) => c.action == 'cards.metadata').single.payload,
      <String, dynamic>{'id': 'card-1'},
    );
    // _busy replaces the list with a spinner, so no second selection is
    // possible while card-1's metadata read is in flight.
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(find.widgetWithText(ListTile, 'Card Two'), findsNothing);
    client.pendingMetadata['card-1']!.complete(const RpcReply(
      action: 'cards.metadata',
      ok: true,
      data: {'id': 'card-1', 'liked': true, 'bookmarked': true},
    ));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('card-detail-card-1')), findsOneWidget);
    expect(
      tester
          .widget<CheckboxListTile>(
            find.widgetWithText(CheckboxListTile, 'Liked'),
          )
          .value,
      isTrue,
    );
    // Selection is re-enabled after completion and card-2 opens clean.
    await tester.tap(find.widgetWithText(ListTile, 'Card Two'));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('card-detail-card-2')), findsOneWidget);
    expect(
      tester
          .widget<CheckboxListTile>(
            find.widgetWithText(CheckboxListTile, 'Liked'),
          )
          .value,
      isFalse,
    );
    expect(
      tester
          .widget<CheckboxListTile>(
            find.widgetWithText(CheckboxListTile, 'Bookmarked'),
          )
          .value,
      isFalse,
    );
  });

  testWidgets('card CRUD surface is available', (tester) async {
    await _pump(tester);

    expect(
      find.text('Card management is not available on the local daemon.'),
      findsNothing,
    );
    expect(find.widgetWithText(FilledButton, 'Create'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Import'), findsOneWidget);
  });
}
