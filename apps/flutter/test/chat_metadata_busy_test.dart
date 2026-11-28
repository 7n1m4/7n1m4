// SPDX-License-Identifier: GPL-3.0-or-later

// Busy-state ownership: a metadata *read* finishing while a metadata *write*
// is still in flight must not re-enable the toggles or drop the spinner. The
// write owns the busy state until its own RPC settles.

import 'dart:async';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_screen.dart';

import 'support/fakes.dart';

class _BusyMetadataClient extends FakeChatClient {
  _BusyMetadataClient({required this.cards});

  final List<Map<String, dynamic>> cards;
  final Completer<void> setGate = Completer<void>();
  Completer<void>? metadataGate;
  bool setFails = false;
  bool liked = false;
  bool bookmarked = false;
  final List<({String action, Map<String, dynamic>? payload})> calls =
      <({String action, Map<String, dynamic>? payload})>[];

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action: action, payload: payload));
    switch (action) {
      case 'sessions.list':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'sessions': <Map<String, dynamic>>[]},
        );
      case 'cards.list':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'cards': cards},
        );
      case 'settings.get':
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'settings': <String, dynamic>{}},
        );
      case 'cards.metadata.set':
        // Hold the write open until the test releases it.
        await setGate.future;
        if (setFails) {
          return RpcReply(
            action: action,
            ok: false,
            error: const RpcError(
              code: 'actions_disabled',
              message: 'actions off',
            ),
          );
        }
        liked = payload?['liked'] == true;
        bookmarked = payload?['bookmarked'] == true;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'id': (payload?['id'] as String?) ?? 'card-1',
            'liked': liked,
            'bookmarked': bookmarked,
          },
        );
      case 'cards.metadata':
        final gate = metadataGate;
        if (gate != null) await gate.future;
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'id': (payload?['id'] as String?) ?? 'card-1',
            'liked': liked,
            'bookmarked': bookmarked,
          },
        );
      default:
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    }
  }
}

void main() {
  testWidgets('a read finishing during an in-flight write keeps toggles busy', (
    tester,
  ) async {
    final client = _BusyMetadataClient(
      cards: const <Map<String, dynamic>>[
        <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
        <String, dynamic>{'id': 'card-2', 'name': 'Card Two'},
      ],
    );
    addTearDown(client.dispose);
    final key = GlobalKey<ChatScreenState>();
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ChatScreen(key: key, client: client),
        ),
      ),
    );
    await tester.pump();
    await tester.pump();

    // Baseline: the initial metadata read has settled, so both toggles work.
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
          .onPressed,
      isNotNull,
    );
    expect(find.byType(CircularProgressIndicator), findsNothing);

    // Start a write that stays in flight until the gate is released.
    await tester.tap(find.byKey(const Key('chat-character-liked')));
    await tester.pump();
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
          .onPressed,
      isNull,
    );
    expect(find.byType(CircularProgressIndicator), findsOneWidget);

    // A fresh metadata read completes while the write is still pending.
    final readsBefore = client.calls
        .where((c) => c.action == 'cards.metadata')
        .length;
    final reloading = key.currentState!.reload();
    await tester.pump();
    await reloading;
    await tester.pump();
    await tester.pump();

    expect(
      client.calls.where((c) => c.action == 'cards.metadata').length,
      readsBefore + 1,
      reason: 'reload issued exactly one fresh metadata read',
    );
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
          .onPressed,
      isNull,
      reason: 'the write is still in flight',
    );
    expect(
      tester
          .widget<IconButton>(
            find.byKey(const Key('chat-character-bookmarked')),
          )
          .onPressed,
      isNull,
      reason: 'the write is still in flight',
    );
    expect(
      find.byType(CircularProgressIndicator),
      findsOneWidget,
      reason: 'the write is still in flight',
    );

    // Positive control: once the write settles, both toggles are usable again.
    client.setGate.complete();
    await tester.pump();
    await tester.pump();
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
          .onPressed,
      isNotNull,
    );
    expect(
      tester
          .widget<IconButton>(
            find.byKey(const Key('chat-character-bookmarked')),
          )
          .onPressed,
      isNotNull,
    );
    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets('a gated metadata read keeps toggles busy without a write', (
    tester,
  ) async {
    final client = _BusyMetadataClient(
      cards: const <Map<String, dynamic>>[
        <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
        <String, dynamic>{'id': 'card-2', 'name': 'Card Two'},
      ],
    );
    addTearDown(client.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: ChatScreen(client: client)),
      ),
    );
    await tester.pump();
    await tester.pump();

    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
          .onPressed,
      isNotNull,
    );
    expect(find.byType(CircularProgressIndicator), findsNothing);

    // Hold the read and switch cards: the row keeps its last confirmed data
    // while the new read is in flight, and no write has been started.
    client.metadataGate = Completer<void>();
    await tester.tap(find.byKey(const Key('chat-character-dropdown')));
    await tester.pumpAndSettle();
    final cardTwo = find.text('Card Two');
    expect(cardTwo, findsOneWidget);
    await tester.tap(cardTwo);
    await tester.pump();

    expect(
      client.calls.where((c) => c.action == 'cards.metadata.set'),
      isEmpty,
      reason: 'no write is in flight',
    );
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
          .onPressed,
      isNull,
      reason: 'the metadata read is still in flight',
    );
    expect(
      tester
          .widget<IconButton>(
            find.byKey(const Key('chat-character-bookmarked')),
          )
          .onPressed,
      isNull,
      reason: 'the metadata read is still in flight',
    );
    expect(
      find.byType(CircularProgressIndicator),
      findsOneWidget,
      reason: 'the metadata read is still in flight',
    );

    client.metadataGate!.complete();
    await tester.pump();
    await tester.pump();
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
          .onPressed,
      isNotNull,
    );
    expect(
      tester
          .widget<IconButton>(
            find.byKey(const Key('chat-character-bookmarked')),
          )
          .onPressed,
      isNotNull,
    );
    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets('a failed write clears busy only at its error terminal', (
    tester,
  ) async {
    final client = _BusyMetadataClient(
      cards: const <Map<String, dynamic>>[
        <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
      ],
    );
    addTearDown(client.dispose);
    final key = GlobalKey<ChatScreenState>();
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ChatScreen(key: key, client: client),
        ),
      ),
    );
    await tester.pump();
    await tester.pump();

    client.setFails = true;
    await tester.tap(find.byKey(const Key('chat-character-liked')));
    await tester.pump();
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
          .onPressed,
      isNull,
    );
    expect(find.byType(CircularProgressIndicator), findsOneWidget);

    // A stale read settles while the failing write is still held open.
    final reloading = key.currentState!.reload();
    await tester.pump();
    await reloading;
    await tester.pump();
    await tester.pump();
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
          .onPressed,
      isNull,
      reason: 'the write has not reached its error terminal',
    );
    expect(find.byType(CircularProgressIndicator), findsOneWidget);

    // Releasing the gate lets the write fail: only its error terminal may
    // clear the busy state.
    client.setGate.complete();
    await tester.pump();
    await tester.pump();
    expect(find.text('actions off'), findsOneWidget);
    expect(find.text('Not liked'), findsOneWidget);
    expect(
      tester
          .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
          .onPressed,
      isNotNull,
      reason: 'the write error terminal cleared the busy flag',
    );
    expect(
      tester
          .widget<IconButton>(
            find.byKey(const Key('chat-character-bookmarked')),
          )
          .onPressed,
      isNotNull,
    );
    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(tester.takeException(), isNull);
  });
}
