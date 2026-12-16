// SPDX-License-Identifier: MIT
import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stickers/sticker_overlay.dart';
import 'package:flutter/gestures.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fakes.dart';

const String _pngB64 =
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw8AAwMCAO+ip1sAAAAASUVORK5CYII=';

Widget _overlayApp(
  StickerPlacementStore store, {
  Duration sweep = const Duration(hours: 1),
  Future<Uint8List?> Function(String)? imageFor,
  DaemonClient? client,
  bool forceClient = false,
  void Function(String)? onRemoved,
  DateTime Function()? now,
}) =>
    MaterialApp(
      home: Scaffold(
        body: Stack(
          fit: StackFit.expand,
          children: [
            StickerOverlay(
              store: store,
              onMoved: (p) => store.move(p.instanceId, p.x, p.y),
              onRemoved: onRemoved ?? store.remove,
              imageFor: forceClient ? null : (imageFor ?? (_) async => Uint8List(0)),
              client: client,
              sweepInterval: sweep,
              now: now,
            ),
          ],
        ),
      ),
    );

class _DelayedListClient extends FakeChatClient {
  final Completer<RpcReply> gate = Completer<RpcReply>();
  int listCalls = 0;
  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    if (action == 'stickers.list') {
      listCalls++;
      return gate.future;
    }
    return super.call(action, payload: payload);
  }
}

void main() {
  test('store clear() drops every placement', () {
    final store = StickerPlacementStore(random: math.Random(1));
    store.spawn('a', x: 0, y: 0);
    store.spawn('b', x: 1, y: 1);
    expect(store.placements, hasLength(2));
    store.clear();
    expect(store.placements, isEmpty);
    store.clear();
    expect(store.placements, isEmpty);
  });

  testWidgets('empty store renders no placement', (tester) async {
    await tester.pumpWidget(_overlayApp(StickerPlacementStore()));
    await tester.pump();
    expect(find.byType(Positioned), findsNothing);
    expect(find.byIcon(Icons.sticky_note_2_outlined), findsNothing);
  });

  testWidgets('hover shows delete button and tapping it calls onRemoved; exit hides it',
      (tester) async {
    final store = StickerPlacementStore(random: math.Random(1));
    final p = store.spawn('cat', x: 100, y: 100, rotation: 0);
    final removed = <String>[];
    await tester.pumpWidget(
      _overlayApp(store, onRemoved: removed.add),
    );
    await tester.pump();
    expect(find.byKey(const Key('sticker-delete-placement')), findsNothing);

    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    addTearDown(mouse.removePointer);
    await mouse.addPointer(location: Offset.zero);
    await mouse.moveTo(tester.getCenter(
      find.byKey(ValueKey('sticker-placement-${p.instanceId}')),
    ));
    await tester.pump();
    expect(find.byKey(const Key('sticker-delete-placement')), findsOneWidget);

    // Move the same mouse pointer directly to the delete button center and
    // click: hover must stay active across the button and invoke onRemoved.
    final deleteFinder = find.byKey(const Key('sticker-delete-placement'));
    final deleteCenter = tester.getCenter(deleteFinder);
    await mouse.moveTo(deleteCenter);
    await tester.pump();
    expect(deleteFinder, findsOneWidget);
    await mouse.down(deleteCenter);
    await tester.pump();
    await mouse.up();
    await tester.pump();
    expect(removed, [p.instanceId]);

    await mouse.moveTo(const Offset(10, 10));
    await tester.pump();
    expect(deleteFinder, findsNothing);
  });

  testWidgets('rotated sticker keeps hover on delete button center and removes cleanly',
      (tester) async {
    final store = StickerPlacementStore(random: math.Random(1));
    final p = store.spawn('cat', x: 120, y: 120, rotation: 8);
    final removed = <String>[];
    await tester.pumpWidget(
      _overlayApp(store, onRemoved: removed.add),
    );
    await tester.pump();

    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    addTearDown(mouse.removePointer);
    await mouse.addPointer(location: Offset.zero);
    await mouse.moveTo(tester.getCenter(
      find.byKey(ValueKey('sticker-placement-${p.instanceId}')),
    ));
    await tester.pump();

    final deleteFinder = find.byKey(const Key('sticker-delete-placement'));
    expect(deleteFinder, findsOneWidget);
    final deleteCenter = tester.getCenter(deleteFinder);
    await mouse.moveTo(deleteCenter);
    await tester.pump();
    expect(deleteFinder, findsOneWidget);
    await mouse.down(deleteCenter);
    await tester.pump();
    await mouse.up();
    await tester.pump();
    expect(removed, [p.instanceId]);
  });

  testWidgets('corrupt image bytes fall back to placeholder via errorBuilder',
      (tester) async {
    final store = StickerPlacementStore(random: math.Random(1));
    store.spawn('bad', x: 10, y: 10, rotation: 0);
    await tester.pumpWidget(
      _overlayApp(store, imageFor: (_) async => Uint8List.fromList([0, 1, 2, 3])),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    expect(find.byIcon(Icons.sticky_note_2_outlined), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('imageFor throwing yields placeholder without exception',
      (tester) async {
    final store = StickerPlacementStore(random: math.Random(1));
    store.spawn('boom', x: 10, y: 10, rotation: 0);
    await tester.pumpWidget(
      _overlayApp(store, imageFor: (_) async => throw StateError('fetch failed')),
    );
    await tester.pump();
    await tester.pump();
    expect(find.byIcon(Icons.sticky_note_2_outlined), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('invalid base64 from client yields placeholder (FormatException)',
      (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    client.onCall = (action, payload) => RpcReply(
          action: action,
          ok: true,
          data: {'id': 'x', 'name': 'X', 'dataB64': '!!!not-base64!!!'},
        );
    final store = StickerPlacementStore(random: math.Random(1));
    store.spawn('x', x: 10, y: 10, rotation: 0);
    await tester.pumpWidget(
      _overlayApp(store, client: client, forceClient: true),
    );
    await tester.pump();
    await tester.pump();
    expect(find.byIcon(Icons.sticky_note_2_outlined), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('client stickers.get throwing yields placeholder (Object catch)',
      (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    client.onCall = (action, payload) => throw const DaemonClientException(
          kind: DaemonFailureKind.notConnected,
          message: 'down',
        );
    final store = StickerPlacementStore(random: math.Random(1));
    store.spawn('x', x: 10, y: 10, rotation: 0);
    await tester.pumpWidget(_overlayApp(store, client: client, forceClient: true));
    await tester.pump();
    await tester.pump();
    expect(find.byIcon(Icons.sticky_note_2_outlined), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('valid base64 from client renders image not placeholder',
      (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    client.onCall = (action, payload) => RpcReply(
          action: action,
          ok: true,
          data: {'id': 'x', 'name': 'X', 'dataB64': _pngB64},
        );
    final store = StickerPlacementStore(random: math.Random(1));
    store.spawn('x', x: 10, y: 10, rotation: 0);
    await tester.pumpWidget(_overlayApp(store, client: client, forceClient: true));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byType(Image), findsOneWidget);
  });

  testWidgets('didUpdateWidget store swap renders new store and refetches image',
      (tester) async {
    var fetches = 0;
    Future<Uint8List?> counting(String id) async {
      fetches++;
      return Uint8List(0);
    }

    final storeA = StickerPlacementStore(random: math.Random(1));
    final pa = storeA.spawn('a', x: 10, y: 10, rotation: 0);
    await tester.pumpWidget(_overlayApp(storeA, imageFor: counting));
    await tester.pump();
    expect(find.byKey(ValueKey('sticker-placement-${pa.instanceId}')), findsOneWidget);
    final fetchesBefore = fetches;
    expect(fetchesBefore, greaterThan(0));

    // Distinct ids: both stores' counters start at `sticker-1`, so the
    // default-ids would make old/new placement keys collide.
    final storeB = StickerPlacementStore(
      random: math.Random(2),
      instanceIdFactory: () => 'sticker-b-1',
    );
    final pb = storeB.spawn('b', x: 20, y: 20, rotation: 0);
    await tester.pumpWidget(_overlayApp(storeB, imageFor: counting));
    await tester.pump();
    await tester.pump();
    expect(find.byKey(ValueKey('sticker-placement-${pb.instanceId}')), findsOneWidget);
    expect(find.byKey(ValueKey('sticker-placement-${pa.instanceId}')), findsNothing);
    expect(fetches, greaterThan(fetchesBefore));
  });

  testWidgets('didUpdateWidget client swap clears cache and refetches',
      (tester) async {
    var callsA = 0, callsB = 0;
    final clientA = FakeChatClient();
    final clientB = FakeChatClient();
    addTearDown(clientA.dispose);
    addTearDown(clientB.dispose);
    clientA.onCall = (a, p) {
      callsA++;
      return RpcReply(action: a, ok: true, data: {'dataB64': _pngB64});
    };
    clientB.onCall = (a, p) {
      callsB++;
      return RpcReply(action: a, ok: true, data: {'dataB64': _pngB64});
    };
    final store = StickerPlacementStore(random: math.Random(1));
    store.spawn('x', x: 10, y: 10, rotation: 0);
    await tester.pumpWidget(_overlayApp(store, client: clientA, forceClient: true));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 20));
    expect(callsA, greaterThan(0));

    await tester.pumpWidget(_overlayApp(store, client: clientB, forceClient: true));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 20));
    expect(callsB, greaterThan(0));
  });

  testWidgets('didUpdateWidget sweepInterval change reschedules sweep',
      (tester) async {
    final t0 = DateTime(2026, 1, 1, 12);
    var clock = t0;
    final store = StickerPlacementStore(now: () => clock, random: math.Random(1));
    final p = store.spawn('cat', x: 10, y: 10, duration: const Duration(seconds: 1));
    await tester.pumpWidget(
      _overlayApp(store, sweep: const Duration(hours: 1), now: () => clock),
    );
    await tester.pump();
    expect(find.byKey(ValueKey('sticker-placement-${p.instanceId}')), findsOneWidget);

    // Swap to 2s cadence; advance clock past expiry and tick.
    await tester.pumpWidget(
      _overlayApp(store, sweep: kStickerSweepInterval, now: () => clock),
    );
    await tester.pump();
    clock = t0.add(const Duration(seconds: 5));
    await tester.pump(const Duration(seconds: 2));
    await tester.pump();
    expect(store.placements, isEmpty);
    expect(find.byKey(ValueKey('sticker-placement-${p.instanceId}')), findsNothing);
  });

  group('StickerSpawnButton extra branches', () {
    Widget app(FakeChatClient c, void Function(String, Duration?) onSpawn) =>
        MaterialApp(
          home: Scaffold(body: StickerSpawnButton(client: c, onSpawn: onSpawn)),
        );

    testWidgets('empty library shows snackbar and does not spawn', (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (a, p) => RpcReply(
            action: a,
            ok: true,
            data: {'stickers': <dynamic>[]},
          );
      var spawned = false;
      await tester.pumpWidget(app(client, (_, _) => spawned = true));
      await tester.tap(find.byKey(const Key('sticker-spawn-button')));
      await tester.pumpAndSettle();
      expect(find.textContaining('No stickers yet'), findsOneWidget);
      expect(spawned, isFalse);
    });

    testWidgets('list error shows snackbar and button re-enables', (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (a, p) => throw const DaemonClientException(
            kind: DaemonFailureKind.rpc,
            message: 'bad reply',
          );
      await tester.pumpWidget(app(client, (_, _) {}));
      await tester.tap(find.byKey(const Key('sticker-spawn-button')));
      await tester.pumpAndSettle();
      expect(find.byType(SnackBar), findsOneWidget);
      final btn = tester.widget<IconButton>(find.byKey(const Key('sticker-spawn-button')));
      expect(btn.onPressed, isNotNull);
    });

    testWidgets('busy while listing disables button and blocks re-entry', (tester) async {
      final client = _DelayedListClient();
      addTearDown(client.dispose);
      addTearDown(() {
        if (!client.gate.isCompleted) {
          client.gate.complete(const RpcReply(
            action: 'stickers.list',
            ok: true,
            data: {'stickers': <dynamic>[]},
          ));
        }
      });
      await tester.pumpWidget(app(client, (_, _) {}));
      await tester.tap(find.byKey(const Key('sticker-spawn-button')));
      await tester.pump();
      final busyBtn =
          tester.widget<IconButton>(find.byKey(const Key('sticker-spawn-button')));
      expect(busyBtn.onPressed, isNull);
      expect(client.listCalls, 1);
      client.gate.complete(const RpcReply(
        action: 'stickers.list',
        ok: true,
        data: {'stickers': <dynamic>[]},
      ));
      await tester.pumpAndSettle();
      final freeBtn =
          tester.widget<IconButton>(find.byKey(const Key('sticker-spawn-button')));
      expect(freeBtn.onPressed, isNotNull);
    });

    testWidgets('dismissing picker spawns nothing and re-enables', (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (a, p) => RpcReply(
            action: a,
            ok: true,
            data: {
              'stickers': [
                {'id': 'cat', 'name': 'Cat', 'size': 1, 'createdAt': 0, 'updatedAt': 0}
              ]
            },
          );
      var spawned = false;
      await tester.pumpWidget(app(client, (_, _) => spawned = true));
      await tester.tap(find.byKey(const Key('sticker-spawn-button')));
      await tester.pumpAndSettle();
      expect(find.text('Spawn a sticker'), findsOneWidget);
      // Dismiss via barrier.
      await tester.tapAt(const Offset(5, 5));
      await tester.pumpAndSettle();
      expect(spawned, isFalse);
      final btn = tester.widget<IconButton>(find.byKey(const Key('sticker-spawn-button')));
      expect(btn.onPressed, isNotNull);
    });

    testWidgets('picking Until removed spawns with null duration', (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (a, p) => RpcReply(
            action: a,
            ok: true,
            data: {
              'stickers': [
                {'id': 'cat', 'name': 'Cat', 'size': 1, 'createdAt': 0, 'updatedAt': 0}
              ]
            },
          );
      String? gotId;
      Duration? gotDur = const Duration(days: 99);
      var called = false;
      await tester.pumpWidget(app(client, (id, d) {
        called = true;
        gotId = id;
        gotDur = d;
      }));
      await tester.tap(find.byKey(const Key('sticker-spawn-button')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('sticker-spawn-cat')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('sticker-duration-none')));
      await tester.pumpAndSettle();
      expect(called, isTrue);
      expect(gotId, 'cat');
      expect(gotDur, isNull);
    });

    testWidgets('picking 5 minutes spawns with 300s duration', (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);
      client.onCall = (a, p) => RpcReply(
            action: a,
            ok: true,
            data: {
              'stickers': [
                {'id': 'dog', 'name': 'Dog', 'size': 1, 'createdAt': 0, 'updatedAt': 0}
              ]
            },
          );
      Duration? gotDur;
      await tester.pumpWidget(app(client, (_, d) => gotDur = d));
      await tester.tap(find.byKey(const Key('sticker-spawn-button')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('sticker-spawn-dog')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('sticker-duration-300')));
      await tester.pumpAndSettle();
      expect(gotDur, const Duration(seconds: 300));
    });
  });
}
