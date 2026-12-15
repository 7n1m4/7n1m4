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
  _BusyMetadataClient({
    required this.cards,
    this.setResults,
    this.perCardMetadata,
  });

  final List<Map<String, dynamic>> cards;
  final Completer<void> setGate = Completer<void>();
  final Completer<void> setGate2 = Completer<void>();
  Completer<void>? metadataGate;
  bool setFails = false;
  bool setThrowsGeneric = false;
  bool metadataFails = false;
  bool liked = false;
  bool bookmarked = false;
  int _setCalls = 0;

  /// Distinct per-write replies so a stale write publishing is observable.
  final List<({bool liked, bool bookmarked})>? setResults;

  /// Distinct per-card reads so a stale card's write publishing is observable.
  final Map<String, ({bool liked, bool bookmarked})>? perCardMetadata;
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
        // Hold each write open until the test releases its own gate.
        final call = _setCalls++;
        await (call == 0 ? setGate : setGate2).future;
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
        if (setThrowsGeneric) throw StateError('generic boom');
        liked = payload?['liked'] == true;
        bookmarked = payload?['bookmarked'] == true;
        final result = setResults != null && call < setResults!.length
            ? setResults![call]
            : (liked: liked, bookmarked: bookmarked);
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'id': (payload?['id'] as String?) ?? 'card-1',
            'liked': result.liked,
            'bookmarked': result.bookmarked,
          },
        );
      case 'cards.metadata':
        final gate = metadataGate;
        if (gate != null) await gate.future;
        if (metadataFails) {
          return RpcReply(
            action: action,
            ok: false,
            error: const RpcError(code: 'read_failed', message: 'read boom'),
          );
        }
        final id = (payload?['id'] as String?) ?? 'card-1';
        final override = perCardMetadata?[id];
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'id': id,
            'liked': override?.liked ?? liked,
            'bookmarked': override?.bookmarked ?? bookmarked,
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

  testWidgets(
    'reverse metadata completion keeps busy until the last response settles',
    (tester) async {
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
      expect(find.byType(CircularProgressIndicator), findsNothing);

      // Operation A: a write held by setGate.
      await tester.tap(find.byKey(const Key('chat-character-liked')));
      await tester.pump();
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      // Operation B: a metadata read held by metadataGate, begun after A.
      final readsBefore = client.calls.where((c) => c.action == 'cards.metadata').length;
      client.metadataGate = Completer<void>();
      await key.currentState!.reload();
      await tester.pump();
      expect(
        client.calls.where((c) => c.action == 'cards.metadata').length,
        readsBefore + 1,
      );
      // Reload removes the entire metadata row until fresh flags arrive.
      expect(find.byKey(const Key('chat-character-metadata')), findsNothing);

      // Release B (the read) first, in reverse start order: A (the write) is
      // still in flight, so busy must survive B's terminal.
      client.metadataGate!.complete();
      await tester.pump();
      await tester.pump();
      expect(
        find.byType(CircularProgressIndicator),
        findsOneWidget,
        reason: 'the write still owns busy after the read settled',
      );
      expect(
        tester
            .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
            .onPressed,
        isNull,
      );
      expect(
        tester
            .widget<IconButton>(
              find.byKey(const Key('chat-character-bookmarked')),
            )
            .onPressed,
        isNull,
      );

      // Release A (the write) last: only now does busy clear.
      client.setGate.complete();
      await tester.pump();
      await tester.pump();
      expect(find.byType(CircularProgressIndicator), findsNothing);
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
      expect(tester.takeException(), isNull);
    },
  );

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

  testWidgets(
    'a failed write while a metadata read overlaps keeps busy until the read settles',
    (tester) async {
      final client = _BusyMetadataClient(
        cards: const <Map<String, dynamic>>[
          <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
          <String, dynamic>{'id': 'card-2', 'name': 'Card Two'},
        ],
      );
      client.setFails = true;
      addTearDown(client.dispose);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: ChatScreen(client: client)),
        ),
      );
      await tester.pump();
      await tester.pump();

      await tester.tap(find.byKey(const Key('chat-character-liked')));
      await tester.pump();
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      // Overlap a gated metadata read, then let the write fail first. Call
      // onChanged directly so the read starts without a dropdown route
      // animation; selecting the same card keeps the write's publish valid.
      final readsBefore = client.calls
          .where((c) => c.action == 'cards.metadata')
          .length;
      client.metadataGate = Completer<void>();
      tester
          .widget<DropdownButton<String?>>(
            find.byKey(const Key('chat-character-dropdown')),
          )
          .onChanged!('card-1');
      await tester.pump();
      await tester.pump();
      expect(
        client.calls.where((c) => c.action == 'cards.metadata').length,
        readsBefore + 1,
        reason: 'the overlapping read actually started',
      );
      expect(
        find.byType(CircularProgressIndicator),
        findsOneWidget,
        reason: 'the gated read owns busy alongside the write',
      );
      client.setGate.complete();
      await tester.pump();
      await tester.pump();
      expect(find.text('actions off'), findsOneWidget);
      expect(
        find.byType(CircularProgressIndicator),
        findsOneWidget,
        reason: 'the overlapping read still owns busy',
      );
      expect(
        tester
            .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
            .onPressed,
        isNull,
      );
      expect(
        tester
            .widget<IconButton>(
          find.byKey(const Key('chat-character-bookmarked')),
        )
            .onPressed,
        isNull,
      );

      client.metadataGate!.complete();
      await tester.pump();
      await tester.pump();
      expect(find.byType(CircularProgressIndicator), findsNothing);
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
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'an older held write cannot clear busy or publish after a newer write starts',
    (tester) async {
      final client = _BusyMetadataClient(
        cards: const <Map<String, dynamic>>[
          <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
        ],
        setResults: const <({bool liked, bool bookmarked})>[
          (liked: true, bookmarked: false),
          (liked: false, bookmarked: true),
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

      // Two taps before any frame: both use the still-enabled handler from the
      // last build, so write 2 supersedes write 1 while both RPCs are held.
      await tester.tap(find.byKey(const Key('chat-character-liked')));
      await tester.tap(find.byKey(const Key('chat-character-liked')));
      await tester.pump();
      expect(
        client.calls.where((c) => c.action == 'cards.metadata.set').length,
        2,
        reason: 'two overlapping writes were issued',
      );
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      // The older write settles first: it owns neither the busy flag nor a
      // publish, because the newer write is still in flight.
      client.setGate.complete();
      await tester.pump();
      await tester.pump();
      expect(
        find.text('Liked'),
        findsNothing,
        reason: 'the superseded write did not publish its metadata',
      );
      expect(
        find.byType(CircularProgressIndicator),
        findsOneWidget,
        reason: 'the newer write still owns busy',
      );
      expect(
        tester
            .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
            .onPressed,
        isNull,
      );

      // Only the newest write's terminal clears busy and publishes.
      client.setGate2.complete();
      await tester.pump();
      await tester.pump();
      expect(find.text('Not liked'), findsOneWidget);
      expect(
        tester
            .widget<Icon>(
              find.descendant(
                of: find.byKey(const Key('chat-character-bookmarked')),
                matching: find.byType(Icon),
              ),
            )
            .icon,
        Icons.bookmark,
        reason: 'the newest write published its own flags',
      );
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(
        tester
            .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
            .onPressed,
        isNotNull,
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a write settling after a card switch cannot publish to the new card',
    (tester) async {
      final client = _BusyMetadataClient(
        cards: const <Map<String, dynamic>>[
          <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
          <String, dynamic>{'id': 'card-2', 'name': 'Card Two'},
        ],
        perCardMetadata: const <String, ({bool liked, bool bookmarked})>{
          'card-1': (liked: false, bookmarked: false),
          'card-2': (liked: true, bookmarked: true),
        },
        // The old card's write reports a different state from card-2's read,
        // so publishing it onto the new selection is observable.
        setResults: const <({bool liked, bool bookmarked})>[
          (liked: false, bookmarked: false),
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
      expect(find.text('Not liked'), findsOneWidget);

      await tester.tap(find.byKey(const Key('chat-character-liked')));
      await tester.pump();
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      // Switch cards while the card-1 write is still held. No pumpAndSettle:
      // the indeterminate spinner animates forever.
      await tester.tap(find.byKey(const Key('chat-character-dropdown')));
      await tester.pump();
      await tester.pump();
      await tester.tap(find.text('Card Two'));
      await tester.pump();
      await tester.pump();
      expect(
        find.text('Liked'),
        findsOneWidget,
        reason: 'card-2 read published',
      );

      // The stale card-1 write settles: busy clears, but card-2 keeps its own
      // metadata.
      client.setGate.complete();
      await tester.pump();
      await tester.pump();
      expect(
        find.text('Liked'),
        findsOneWidget,
        reason: 'the old card write did not overwrite the new selection',
      );
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(
        tester
            .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
            .onPressed,
        isNotNull,
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a failing metadata read clears only the read flag, not an in-flight write',
    (tester) async {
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

      await tester.tap(find.byKey(const Key('chat-character-liked')));
      await tester.pump();
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      // A card switch issues a read without clearing the last confirmed card
      // metadata (unlike reload), so the row and its write spinner stay visible
      // even when that read fails.
      client.metadataFails = true;
      await tester.tap(find.byKey(const Key('chat-character-dropdown')));
      await tester.pump();
      await tester.pump();
      await tester.tap(find.text('Card Two'));
      await tester.pump();
      await tester.pump();
      expect(find.text('read boom'), findsOneWidget);
      expect(
        find.byType(CircularProgressIndicator),
        findsOneWidget,
        reason: 'the read onError must not clear the write flag',
      );
      expect(
        tester
            .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
            .onPressed,
        isNull,
      );

      client.setGate.complete();
      await tester.pump();
      await tester.pump();
      expect(find.byType(CircularProgressIndicator), findsNothing);
      expect(
        tester
            .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
            .onPressed,
        isNotNull,
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a generic write failure clears the write flag at its catch terminal',
    (tester) async {
      final client = _BusyMetadataClient(
        cards: const <Map<String, dynamic>>[
          <String, dynamic>{'id': 'card-1', 'name': 'Card One'},
        ],
      );
      client.setThrowsGeneric = true;
      addTearDown(client.dispose);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: ChatScreen(client: client)),
        ),
      );
      await tester.pump();
      await tester.pump();

      await tester.tap(find.byKey(const Key('chat-character-liked')));
      await tester.pump();
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      client.setGate.complete();
      await tester.pump();
      await tester.pump();
      expect(
        find.textContaining('Could not update card metadata'),
        findsOneWidget,
      );
      expect(
        find.byType(CircularProgressIndicator),
        findsNothing,
        reason: 'the generic write catch must clear the write flag',
      );
      expect(
        tester
            .widget<IconButton>(find.byKey(const Key('chat-character-liked')))
            .onPressed,
        isNotNull,
      );
      expect(tester.takeException(), isNull);
    },
  );
}
