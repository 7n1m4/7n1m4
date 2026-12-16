// SPDX-License-Identifier: MIT
import 'package:anima_control/features/stickers/sticker_placement.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  final created = DateTime.utc(2026, 1, 2, 3, 4, 5);
  final expires = DateTime.utc(2026, 1, 2, 4, 4, 5);

  StickerPlacement make({DateTime? expiresAt}) => StickerPlacement(
        instanceId: 'inst-1',
        stickerId: 'stk-9',
        x: 10,
        y: 20,
        rotation: 30,
        scale: 1.5,
        createdAt: created,
        expiresAt: expiresAt,
      );

  group('StickerPlacement construction', () {
    test('stores every field verbatim', () {
      final p = make(expiresAt: expires);
      expect(p.instanceId, 'inst-1');
      expect(p.stickerId, 'stk-9');
      expect(p.x, 10);
      expect(p.y, 20);
      expect(p.rotation, 30);
      expect(p.scale, 1.5);
      expect(p.createdAt, created);
      expect(p.expiresAt, expires);
    });

    test('expiresAt defaults to null (stays until removed)', () {
      expect(make().expiresAt, isNull);
    });

    test('accepts zero, negative and fractional geometry without clamping', () {
      final p = StickerPlacement(
        instanceId: 'a',
        stickerId: 'b',
        x: -12.5,
        y: 0,
        rotation: -270.25,
        scale: 0,
        createdAt: created,
      );
      expect(p.x, -12.5);
      expect(p.y, 0);
      expect(p.rotation, -270.25);
      expect(p.scale, 0);
    });

    test('empty ids are stored as-is', () {
      final p = StickerPlacement(
        instanceId: '',
        stickerId: '',
        x: 0,
        y: 0,
        rotation: 0,
        scale: 1,
        createdAt: created,
      );
      expect(p.instanceId, '');
      expect(p.stickerId, '');
    });
  });

  group('copyWith', () {
    test('no args returns placement with identical field values', () {
      final p = make(expiresAt: expires);
      final c = p.copyWith();
      expect(c.instanceId, 'inst-1');
      expect(c.stickerId, 'stk-9');
      expect(c.x, 10);
      expect(c.y, 20);
      expect(c.rotation, 30);
      expect(c.scale, 1.5);
      expect(c.createdAt, created);
      expect(c.expiresAt, expires);
    });

    test('overrides each geometry field independently and others preserved', () {
      final p = make(expiresAt: expires);
      final c = p.copyWith(x: 99, rotation: -45, scale: 2.25);
      expect(c.x, 99);
      expect(c.y, 20);
      expect(c.rotation, -45);
      expect(c.scale, 2.25);
      expect(c.expiresAt, expires);
      // y-only override
      final c2 = p.copyWith(y: 7.5);
      expect(c2.y, 7.5);
      expect(c2.x, 10);
      expect(c2.rotation, 30);
      expect(c2.scale, 1.5);
    });

    test('preserves immutable identity fields and does not mutate original', () {
      final p = make();
      final c = p.copyWith(x: 1, y: 2, rotation: 3, scale: 4, expiresAt: expires);
      expect(c.instanceId, p.instanceId);
      expect(c.stickerId, p.stickerId);
      expect(c.createdAt, p.createdAt);
      expect(p.x, 10);
      expect(p.y, 20);
      expect(p.rotation, 30);
      expect(p.scale, 1.5);
      expect(p.expiresAt, isNull);
    });

    test('sets a new expiry on a placement that had none', () {
      final c = make().copyWith(expiresAt: expires);
      expect(c.expiresAt, expires);
    });

    test('omitting expiresAt keeps existing expiry', () {
      final c = make(expiresAt: expires).copyWith(x: 42);
      expect(c.expiresAt, expires);
    });

    test('clearExpiry true nulls expiry (lines 47-48 branch)', () {
      final c = make(expiresAt: expires).copyWith(clearExpiry: true);
      expect(c.expiresAt, isNull);
    });

    test('clearExpiry true wins over an explicit expiresAt argument', () {
      final other = DateTime.utc(2030, 6, 6);
      final c = make(expiresAt: expires)
          .copyWith(expiresAt: other, clearExpiry: true);
      expect(c.expiresAt, isNull);
    });

    test('clearExpiry false applies explicit expiresAt override', () {
      final other = DateTime.utc(2030, 6, 6);
      final c = make(expiresAt: expires)
          .copyWith(expiresAt: other, clearExpiry: false);
      expect(c.expiresAt, other);
    });

    test('clearExpiry on a placement without expiry stays null', () {
      final c = make().copyWith(clearExpiry: true);
      expect(c.expiresAt, isNull);
      expect(c.x, 10);
    });

    test('zero-valued overrides are applied, not treated as absent', () {
      final c = make().copyWith(x: 0, y: 0, rotation: 0, scale: 0);
      expect(c.x, 0);
      expect(c.y, 0);
      expect(c.rotation, 0);
      expect(c.scale, 0);
      expect(c.instanceId, 'inst-1');
    });

    test('chained copyWith accumulates overrides', () {
      final c = make().copyWith(x: 1).copyWith(y: 2).copyWith(scale: 3);
      expect(c.x, 1);
      expect(c.y, 2);
      expect(c.rotation, 30);
      expect(c.scale, 3);
    });
  });
}
