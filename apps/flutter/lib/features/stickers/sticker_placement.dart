// SPDX-License-Identifier: GPL-3.0-or-later

/// One ephemeral sticker instance on the stage (deleted Vue
/// `StickerPlacement` in `packages/stage-ui/src/stores/stickers.ts`,
/// web-death C3 `f40c2d277`).
///
/// `x`/`y` are logical pixels from the stage stack's top-left; `rotation` is
/// degrees. Placements are client-local render state only: nothing about
/// them is persisted or sent to the daemon.
class StickerPlacement {
  const StickerPlacement({
    required this.instanceId,
    required this.stickerId,
    required this.x,
    required this.y,
    required this.rotation,
    required this.scale,
    required this.createdAt,
    this.expiresAt,
  });

  /// Unique per spawn; the identity drag/remove act on.
  final String instanceId;

  /// Daemon sticker id (`stickers.list` / `stickers.get`).
  final String stickerId;
  final double x;
  final double y;
  final double rotation;
  final double scale;
  final DateTime createdAt;

  /// Null means the sticker stays until removed (TS semantics).
  final DateTime? expiresAt;

  StickerPlacement copyWith({
    double? x,
    double? y,
    double? rotation,
    double? scale,
    DateTime? expiresAt,
    bool clearExpiry = false,
  }) {
    return StickerPlacement(
      instanceId: instanceId,
      stickerId: stickerId,
      x: x ?? this.x,
      y: y ?? this.y,
      rotation: rotation ?? this.rotation,
      scale: scale ?? this.scale,
      createdAt: createdAt,
      expiresAt: clearExpiry ? null : (expiresAt ?? this.expiresAt),
    );
  }
}
