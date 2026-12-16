// SPDX-License-Identifier: MIT

// Deterministic unit tests for the exact public API of
// apps/flutter/lib/features/stickers/sticker_placement.dart: field storage,
// geometry bounds, expiry/lifetime (null vs timed), copyWith expiry
// transitions, and identity-based equality. There is no ==, hashCode,
// toJson or fromJson on StickerPlacement, so equality is identity-based and
// no serialization exists. No platform channels, widget pumps, or golden
// artifacts involved.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stickers/sticker_placement.dart';

void main() {
  final created = DateTime(2026, 1, 2, 3, 4, 5);
  final expires = DateTime(2026, 1, 2, 4, 4, 5);

  StickerPlacement make({
    double x = 10,
    double y = 20,
    double rotation = 30,
    double scale = 1.5,
    DateTime? expiresAt,
  }) =>
      StickerPlacement(
        instanceId: 'inst-1',
        stickerId: 'stk-9',
        x: x,
        y: y,
        rotation: rotation,
        scale: scale,
        createdAt: created,
        expiresAt: expiresAt,
      );

  group('StickerPlacement field storage and geometry bounds', () {
    test('stores every field verbatim, including position presets and scale bounds', () {
      final p = make(x: -12.5, y: 0, rotation: -270.25, scale: 0, expiresAt: expires);
      expect(p.instanceId, 'inst-1');
      expect(p.stickerId, 'stk-9');
      expect(p.x, -12.5);
      expect(p.y, 0);
      expect(p.rotation, -270.25);
      expect(p.scale, 0);
      expect(p.createdAt, created);
      expect(p.expiresAt, expires);
    });

    test('scale accepts boundary and extreme values without clamping', () {
      expect(make(scale: 0).scale, 0);
      expect(make(scale: -0.5).scale, -0.5);
      expect(make(scale: 0.25).scale, 0.25);
      expect(make(scale: 1.0).scale, 1.0);
      expect(make(scale: 1e6).scale, 1e6);
    });

    test('expiresAt defaults to null (stays until removed); timed expiry stored verbatim', () {
      expect(make().expiresAt, isNull);
      expect(make(expiresAt: expires).expiresAt, expires);
    });
  });

  group('StickerPlacement copyWith expiry transitions', () {
    test('clearExpiry true nulls a timed expiry and wins over an explicit expiresAt', () {
      expect(make(expiresAt: expires).copyWith(clearExpiry: true).expiresAt, isNull);
      final other = DateTime(2030, 6, 6);
      expect(
        make(expiresAt: expires).copyWith(expiresAt: other, clearExpiry: true).expiresAt,
        isNull,
      );
    });

    test('clearExpiry false applies the explicit expiresAt override; omitting keeps existing', () {
      final other = DateTime(2030, 6, 6);
      expect(
        make(expiresAt: expires).copyWith(expiresAt: other, clearExpiry: false).expiresAt,
        other,
      );
      expect(make(expiresAt: expires).copyWith(x: 42).expiresAt, expires);
      expect(make().copyWith(clearExpiry: true).expiresAt, isNull);
    });

    test('copyWith adds a timed expiry to a placement that had none', () {
      expect(make().copyWith(expiresAt: expires).expiresAt, expires);
    });
  });

  group('StickerPlacement equality semantics', () {
    test('equality is identity-based: equal values are not equal, self is equal', () {
      final a = make(expiresAt: expires);
      final b = make(expiresAt: expires);
      expect(a, isNot(equals(b)));
      expect(a, equals(a));
      expect(b, equals(b));
    });

    test('copyWith preserves identity fields; identity equality still holds per instance', () {
      final p = make(expiresAt: expires);
      final c = p.copyWith(x: 99);
      expect(c.instanceId, p.instanceId);
      expect(c.stickerId, p.stickerId);
      expect(c.createdAt, p.createdAt);
      expect(c, isNot(equals(p)));
      expect(c, equals(c));
    });
  });
}
