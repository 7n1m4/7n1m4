// SPDX-License-Identifier: GPL-3.0-or-later

// Sticker stage overlay coverage: spawn defaults and the 2s expiry sweep
// mirror the Vue store (`packages/stage-ui/src/stores/stickers.ts`), drags
// update the ephemeral placement, and the stage spawn button lists the
// daemon library (`stickers.list`) before placing anything. Bytes come from
// an injected image source or the fake client's `stickers.get`; nothing is
// persisted.

import 'dart:math' as math;
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:anima_control/features/stickers/sticker_overlay.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/fakes.dart';

/// 1x1 transparent PNG.
const String _pngB64 =
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8Xw8AAwMCAO+ip1sAAAAASUVORK5CYII=';

void main() {
  group('StickerPlacementStore spawn', () {
    test(
      'defaults mirror the TS spawn (creeked rotation, scale 1, no expiry)',
      () {
        final store = StickerPlacementStore(random: math.Random(7));
        final placement = store.spawn('cat', viewport: const Size(1000, 800));

        expect(placement.stickerId, 'cat');
        expect(placement.instanceId, isNotEmpty);
        expect(placement.scale, 1);
        expect(placement.expiresAt, isNull);
        expect(placement.rotation.abs(), inInclusiveRange(3, 8));
        // TS scatter band: 10% to 90% of the viewport.
        expect(placement.x, inInclusiveRange(100, 900));
        expect(placement.y, inInclusiveRange(80, 720));
        expect(store.placements, <dynamic>[placement]);
      },
    );

    test('explicit position, rotation and duration win over the defaults', () {
      final now = DateTime(2026, 1, 1, 12);
      final store = StickerPlacementStore(
        now: () => now,
        random: math.Random(7),
      );
      final placement = store.spawn(
        'cat',
        x: 42,
        y: 84,
        rotation: -12,
        scale: 2,
        duration: const Duration(seconds: 30),
      );

      expect(placement.x, 42);
      expect(placement.y, 84);
      expect(placement.rotation, -12);
      expect(placement.scale, 2);
      expect(placement.createdAt, now);
      expect(placement.expiresAt, now.add(const Duration(seconds: 30)));
    });
  });

  group('StickerPlacementStore expiry sweep', () {
    test('purges only expired placements and reports the count', () {
      var now = DateTime(2026, 1, 1, 12);
      final store = StickerPlacementStore(
        now: () => now,
        random: math.Random(7),
      );
      final eternal = store.spawn('eternal', x: 0, y: 0);
      final short = store.spawn(
        'short',
        x: 0,
        y: 0,
        duration: const Duration(seconds: 10),
      );
      final long = store.spawn(
        'long',
        x: 0,
        y: 0,
        duration: const Duration(hours: 1),
      );

      now = now.add(const Duration(seconds: 10));
      // TS predicate: kept while `expiresAt > now`, so exactly-at-expiry goes.
      expect(store.sweepExpired(), 1);
      expect(store.placements, <dynamic>[eternal, long]);
      expect(store.placements, isNot(contains(short)));

      now = now.add(const Duration(hours: 2));
      expect(store.sweepExpired(), 1);
      expect(store.placements, <dynamic>[eternal]);
      expect(store.sweepExpired(), 0);
    });

    test('move and remove act on one instance only', () {
      final store = StickerPlacementStore(random: math.Random(7));
      final first = store.spawn('a', x: 10, y: 20);
      final second = store.spawn('b', x: 30, y: 40);

      store.move(first.instanceId, 99, 88);
      expect(store.placements.first.x, 99);
      expect(store.placements.first.y, 88);
      expect(store.placements.last, second);

      store.move('missing', 0, 0);
      expect(store.placements, hasLength(2));

      store.remove(first.instanceId);
      expect(store.placements, <dynamic>[second]);
    });
  });

  group('StickerOverlay widget', () {
    Future<StickerPlacementStore> pumpOverlay(
      WidgetTester tester,
      StickerPlacementStore store, {
      Duration sweepInterval = const Duration(hours: 1),
    }) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Stack(
              fit: StackFit.expand,
              children: <Widget>[
                StickerOverlay(
                  store: store,
                  onMoved: (placement) => store.move(
                    placement.instanceId,
                    placement.x,
                    placement.y,
                  ),
                  onRemoved: store.remove,
                  imageFor: (_) async => Uint8List(0),
                  sweepInterval: sweepInterval,
                ),
              ],
            ),
          ),
        ),
      );
      await tester.pump();
      return store;
    }

    testWidgets('spawn renders the placement at its coordinates', (
      tester,
    ) async {
      final store = StickerPlacementStore(random: math.Random(7));
      final placement = store.spawn('cat', x: 120, y: 60, rotation: 5);
      await pumpOverlay(tester, store);

      final positioned = tester.widget<Positioned>(
        find.byKey(
          ValueKey<String>('sticker-placement-${placement.instanceId}'),
        ),
      );
      expect(positioned.left, 120);
      expect(positioned.top, 60);
    });

    testWidgets('drag moves the placement in the store', (tester) async {
      final store = StickerPlacementStore(random: math.Random(7));
      final placement = store.spawn('cat', x: 100, y: 100, rotation: 0);
      await pumpOverlay(tester, store);

      final finder = find.byKey(
        ValueKey<String>('sticker-placement-${placement.instanceId}'),
      );
      final gesture = await tester.startGesture(tester.getCenter(finder));
      await gesture.moveBy(const Offset(45, 30));
      await tester.pump();
      await gesture.up();
      await tester.pump();

      expect(store.placements.single.x, 145);
      expect(store.placements.single.y, 130);
    });

    testWidgets('the 2s sweep removes expired stickers from the tree', (
      tester,
    ) async {
      final t0 = DateTime(2026, 1, 1, 12);
      var clock = t0;
      final store = StickerPlacementStore(
        now: () => clock,
        random: math.Random(7),
      );
      final placement = store.spawn(
        'cat',
        x: 10,
        y: 10,
        duration: const Duration(seconds: 1),
      );
      await pumpOverlay(tester, store, sweepInterval: kStickerSweepInterval);
      expect(
        find.byKey(
          ValueKey<String>('sticker-placement-${placement.instanceId}'),
        ),
        findsOneWidget,
      );

      // The sweep reads the injected clock; advance past expiry, then let
      // the fake-async 2s tick fire the sweep.
      clock = t0.add(const Duration(seconds: 2));
      await tester.pump(const Duration(seconds: 2));
      await tester.pump();
      expect(store.placements, isEmpty);
      expect(
        find.byKey(
          ValueKey<String>('sticker-placement-${placement.instanceId}'),
        ),
        findsNothing,
      );
    });

    testWidgets(
      'earlier sticker expires while later sticker remains',
      (tester) async {
        final t0 = DateTime(2026, 1, 1, 12);
        var clock = t0;
        final store = StickerPlacementStore(
          now: () => clock,
          random: math.Random(7),
        );
        final earlier = store.spawn(
          'a',
          x: 10,
          y: 10,
          duration: const Duration(seconds: 10),
        );
        clock = t0.add(const Duration(seconds: 5));
        final later = store.spawn(
          'b',
          x: 200,
          y: 200,
          duration: const Duration(seconds: 10),
        );
        await pumpOverlay(
          tester,
          store,
          sweepInterval: kStickerSweepInterval,
        );
        expect(tester.widgetList(find.byType(Positioned)).length, greaterThanOrEqualTo(2));
        expect(
          find.byKey(
            ValueKey<String>('sticker-placement-${earlier.instanceId}'),
          ),
          findsOneWidget,
        );
        expect(
          find.byKey(
            ValueKey<String>('sticker-placement-${later.instanceId}'),
          ),
          findsOneWidget,
        );

        // Past the earlier expiry (t0+10s) but before the later (t0+15s).
        clock = t0.add(const Duration(seconds: 11));
        await tester.pump(const Duration(seconds: 2));
        await tester.pump();
        expect(store.placements, <dynamic>[later]);
        expect(
          find.byKey(
            ValueKey<String>('sticker-placement-${earlier.instanceId}'),
          ),
          findsNothing,
        );
        expect(
          find.byKey(
            ValueKey<String>('sticker-placement-${later.instanceId}'),
          ),
          findsOneWidget,
        );
      },
    );
  });

  group('stage spawn wiring', () {
    testWidgets(
      'the spawn button lists the daemon library and places a sticker',
      (tester) async {
        final client = FakeChatClient();
        final state = StageRenderState();
        addTearDown(client.dispose);
        addTearDown(state.dispose);
        client.onCall = (action, payload) {
          switch (action) {
            case 'stickers.list':
              return RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{
                  'stickers': <Map<String, dynamic>>[
                    <String, dynamic>{
                      'id': 'cat',
                      'name': 'Cat',
                      'size': 70,
                      'createdAt': 1700000000000,
                      'updatedAt': 1700000000000,
                    },
                  ],
                },
              );
            case 'stickers.get':
              return RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{
                  'id': payload?['id'],
                  'name': 'Cat',
                  'dataB64': _pngB64,
                },
              );
            default:
              return RpcReply(
                action: action,
                ok: true,
                data: <String, dynamic>{},
              );
          }
        };

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: StageScreen(client: client, render: state),
            ),
          ),
        );
        await tester.pump();
        expect(find.byKey(const Key('sticker-spawn-button')), findsOneWidget);
        expect(
          find.byKey(const Key('sticker-placement-sticker-1')),
          findsNothing,
        );

        await tester.tap(find.byKey(const Key('sticker-spawn-button')));
        await tester.pumpAndSettle();
        await tester.tap(
          find.byKey(const ValueKey<String>('sticker-spawn-cat')),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const Key('sticker-duration-60')));
        await tester.pumpAndSettle();

        expect(
          find.byKey(const Key('sticker-placement-sticker-1')),
          findsOneWidget,
        );
      },
    );
  });
}
