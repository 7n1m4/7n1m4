// SPDX-License-Identifier: MIT

// Stage sticker overlay: the Flutter port of the deleted Vue sticker stack
// (`components/scenarios/stickers/sticker-stack.vue` + `sticker-widget.vue`
// over the `useStickersStore` placements in
// `packages/stage-ui/src/stores/stickers.ts`, web-death C3 `f40c2d277`).
//
// Placements are ephemeral client state: spawn defaults (rotation jitter,
// omitted duration = no expiry, 10-90% viewport scatter) and the 2s expiry
// sweep mirror the TS store verbatim. Bytes come from the daemon
// (`stickers.list` / `stickers.get`, same as the manager screen); nothing
// about a placement is persisted or written back.

import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';
import '../../ui/app_snackbar.dart';
import 'sticker_placement.dart';

/// Sweep cadence of the TS store (`useIntervalFn(..., 2000)`), kept so an
/// expired sticker lingers at most one extra tick, exactly like Vue.
const Duration kStickerSweepInterval = Duration(seconds: 2);

/// TS default lifespan when `duration` is omitted is "no expiry"; the
/// `spawn_sticker` tool passes its own default. The overlay's spawn button
/// asks for an explicit duration, so this is only the fallback for callers
/// that pass none.
const Duration kStickerDefaultDuration = Duration(seconds: 60);

/// Displayed sticker box, mirroring the Vue widget's `min-w-32 min-h-32`
/// frame with a capped image.
const double kStickerBoxSize = 128;
const double kStickerImageSize = 96;
const double _kDeleteButtonOverhang = 8;

/// Ephemeral placement store for one stage surface.
///
/// Injectable [now] / [random] / [instanceIdFactory] keep spawn and sweep
/// deterministic in tests; production uses the clock, an unseeded [math.Random]
/// and a counter id (instance ids never leave the client, unlike the TS
/// `nanoid`).
class StickerPlacementStore {
  StickerPlacementStore({
    DateTime Function()? now,
    math.Random? random,
    this._instanceIdFactory,
  }) : _now = now ?? DateTime.now,
       _random = random ?? math.Random();

  final DateTime Function() _now;
  final math.Random _random;
  final String Function()? _instanceIdFactory;
  int _counter = 0;

  final List<StickerPlacement> _placements = <StickerPlacement>[];

  /// Active placements, oldest first (spawn order = paint order).
  List<StickerPlacement> get placements =>
      List<StickerPlacement>.unmodifiable(_placements);

  /// Spawn [stickerId] at [x]/[y] logical px. Omitted coordinates land in
  /// the 10-90% band of [viewport], like the TS `spawnSticker`. [duration]
  /// sets `expiresAt = now + duration`; null means no expiry.
  StickerPlacement spawn(
    String stickerId, {
    double? x,
    double? y,
    double? rotation,
    double scale = 1,
    Duration? duration,
    Size viewport = const Size(1000, 1000),
  }) {
    final createdAt = _now();
    // TS: "(3 + Math.random() * 5) * direction" — a ±3-8° creek.
    final resolvedRotation =
        rotation ??
        (3 + _random.nextDouble() * 5) * (_random.nextBool() ? 1 : -1);
    final placement = StickerPlacement(
      instanceId: _instanceIdFactory?.call() ?? 'sticker-${++_counter}',
      stickerId: stickerId,
      x: x ?? viewport.width * (0.1 + _random.nextDouble() * 0.8),
      y: y ?? viewport.height * (0.1 + _random.nextDouble() * 0.8),
      rotation: resolvedRotation,
      scale: scale,
      createdAt: createdAt,
      expiresAt: duration == null ? null : createdAt.add(duration),
    );
    _placements.add(placement);
    return placement;
  }

  /// Drop expired placements; returns how many were purged. Mirrors the TS
  /// sweep predicate `!p.expiresAt || p.expiresAt > now`.
  int sweepExpired([DateTime? at]) {
    final now = at ?? _now();
    final before = _placements.length;
    _placements.removeWhere(
      (placement) =>
          placement.expiresAt != null && !placement.expiresAt!.isAfter(now),
    );
    return before - _placements.length;
  }

  /// Move one placement; unknown ids are a no-op (TS `updatePlacement`).
  void move(String instanceId, double x, double y) {
    final index = _placements.indexWhere((p) => p.instanceId == instanceId);
    if (index < 0) return;
    _placements[index] = _placements[index].copyWith(x: x, y: y);
  }

  void remove(String instanceId) =>
      _placements.removeWhere((p) => p.instanceId == instanceId);

  void clear() => _placements.clear();
}

/// Positioned sticker stack for the stage.
///
/// Renders every placement in [store] at its `x`/`y` with its rotation and
/// scale; drags update the store through [onMoved] (the stage screen feeds
/// the result back) and the hover ✕ removes through [onRemoved]. The 2s
/// expiry sweep runs for the overlay's lifetime. [imageFor] resolves sticker
/// bytes; [client] is the production default (`stickers.get`, decoded like
/// the manager's preview).
class StickerOverlay extends StatefulWidget {
  const StickerOverlay({
    super.key,
    required this.store,
    required this.onMoved,
    required this.onRemoved,
    this.client,
    this.imageFor,
    this.sweepInterval = kStickerSweepInterval,
    this.now,
  });

  final StickerPlacementStore store;
  final void Function(StickerPlacement placement) onMoved;
  final void Function(String instanceId) onRemoved;
  final DaemonClient? client;

  /// Injectable byte source for tests; null falls back to [client].
  final Future<Uint8List?> Function(String stickerId)? imageFor;

  /// Expiry sweep cadence. Tests may pass a long interval and drive
  /// [StickerPlacementStore.sweepExpired] by hand instead.
  final Duration sweepInterval;

  /// Injectable clock for the expiring fade; defaults to the wall clock.
  final DateTime Function()? now;

  @override
  State<StickerOverlay> createState() => _StickerOverlayState();
}

class _StickerOverlayState extends State<StickerOverlay> {
  Timer? _sweep;
  // Bytes are immutable per sticker id, so cache decoded images for the
  // overlay's lifetime instead of refetching on every rebuild.
  final Map<String, Future<Uint8List?>> _imageCache =
      <String, Future<Uint8List?>>{};
  int _generation = 0;

  @override
  void initState() {
    super.initState();
    _sweep = Timer.periodic(widget.sweepInterval, (_) => _sweepNow());
  }

  @override
  void didUpdateWidget(StickerOverlay oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.sweepInterval != widget.sweepInterval) {
      _sweep?.cancel();
      _sweep = Timer.periodic(widget.sweepInterval, (_) => _sweepNow());
    }
    if (oldWidget.store != widget.store || oldWidget.client != widget.client) {
      _generation++;
      _imageCache.clear();
    }
  }

  @override
  void dispose() {
    _sweep?.cancel();
    super.dispose();
  }

  void _sweepNow() {
    if (!mounted) return;
    if (widget.store.sweepExpired() > 0) setState(() {});
  }

  Future<Uint8List?> _loadImage(String stickerId) {
    final cached = _imageCache[stickerId];
    if (cached != null) return cached;
    final future = _fetchImage(stickerId);
    _imageCache[stickerId] = future;
    return future;
  }

  Future<Uint8List?> _fetchImage(String stickerId) async {
    final generation = _generation;
    try {
      final custom = widget.imageFor;
      if (custom != null) return await custom(stickerId);
      final client = widget.client;
      if (client == null) return null;
      final data = await client.stickersGet(stickerId);
      if (generation != _generation) return null;
      try {
        return base64Decode(data.dataB64);
      } on FormatException {
        return null;
      }
    } on Object {
      // A failed fetch paints the placeholder frame; surfacing a snackbar
      // from a background image load would spam the stage.
      return null;
    }
  }

  @override
  Widget build(BuildContext context) {
    final placements = widget.store.placements;
    if (placements.isEmpty) return const SizedBox.shrink();
    final now = widget.now?.call() ?? DateTime.now();
    return Stack(
      fit: StackFit.expand,
      clipBehavior: Clip.none,
      children: <Widget>[
        for (final placement in placements)
          Positioned(
            key: ValueKey<String>('sticker-placement-${placement.instanceId}'),
            left: placement.x,
            top: placement.y,
            child: _StickerWidget(
              placement: placement,
              now: now,
              image: _loadImage(placement.stickerId),
              onMove: (x, y) => widget.onMoved(placement.copyWith(x: x, y: y)),
              onDelete: () => widget.onRemoved(placement.instanceId),
            ),
          ),
      ],
    );
  }
}

class _StickerWidget extends StatefulWidget {
  const _StickerWidget({
    required this.placement,
    required this.now,
    required this.image,
    required this.onMove,
    required this.onDelete,
  });

  final StickerPlacement placement;
  final DateTime now;
  final Future<Uint8List?> image;
  final void Function(double x, double y) onMove;
  final VoidCallback onDelete;

  @override
  State<_StickerWidget> createState() => _StickerWidgetState();
}

class _StickerWidgetState extends State<_StickerWidget> {
  bool _hovered = false;

  /// True in the last 5s before expiry, mirroring the Vue widget's fade.
  bool get _expiring {
    final expiresAt = widget.placement.expiresAt;
    if (expiresAt == null) return false;
    return expiresAt.difference(widget.now) < const Duration(seconds: 5);
  }

  @override
  Widget build(BuildContext context) {
    final placement = widget.placement;
    // Hover wiggles the creeked angle by ±4° in Vue; kept deterministic
    // here (no per-frame RNG during a hover).
    final rotation = placement.rotation + (_hovered ? 4 : 0);
    final angleRad = rotation * math.pi / 180;
    const hitBoxSize = kStickerBoxSize + _kDeleteButtonOverhang * 2;
    return Transform.rotate(
      angle: angleRad,
      child: Transform.scale(
        scale: placement.scale,
        child: MouseRegion(
          onEnter: (_) => setState(() => _hovered = true),
          onExit: (_) => setState(() => _hovered = false),
          child: GestureDetector(
            onPanUpdate: (details) {
              final cosA = math.cos(angleRad);
              final sinA = math.sin(angleRad);
              final sx = details.delta.dx * placement.scale;
              final sy = details.delta.dy * placement.scale;
              widget.onMove(
                placement.x + sx * cosA - sy * sinA,
                placement.y + sx * sinA + sy * cosA,
              );
            },
            child: Opacity(
              opacity: _expiring ? 0.4 : 1,
              child: Container(
                constraints: const BoxConstraints(
                  minWidth: hitBoxSize,
                  minHeight: hitBoxSize,
                ),
                child: Stack(
                  clipBehavior: Clip.none,
                  children: <Widget>[
                    Center(
                      child: SizedBox(
                        width: kStickerImageSize,
                        height: kStickerImageSize,
                        child: FutureBuilder<Uint8List?>(
                          future: widget.image,
                          builder: (context, snapshot) {
                            final bytes = snapshot.data;
                            if (bytes == null || bytes.isEmpty) {
                              return const Icon(
                                Icons.sticky_note_2_outlined,
                                size: kStickerImageSize,
                              );
                            }
                            return Image.memory(
                              bytes,
                              fit: BoxFit.contain,
                              errorBuilder: (context, error, stackTrace) =>
                                  const Icon(
                                    Icons.sticky_note_2_outlined,
                                    size: kStickerImageSize,
                                  ),
                            );
                          },
                        ),
                      ),
                    ),
                    if (_hovered)
                      Positioned(
                        right: 0,
                        top: 0,
                        child: SizedBox(
                          width: 20,
                          height: 20,
                          child: IconButton(
                            key: const Key('sticker-delete-placement'),
                            tooltip: 'Remove sticker',
                            padding: EdgeInsets.zero,
                            style: IconButton.styleFrom(
                              backgroundColor: Colors.redAccent,
                              foregroundColor: Colors.white,
                            ),
                            icon: const Icon(Icons.close, size: 14),
                            onPressed: widget.onDelete,
                          ),
                        ),
                      ),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Small spawn affordance for the stage: lists the daemon library
/// (`stickers.list`, the manager's fetch pattern) and spawns the picked
/// sticker through [onSpawn]. Library and picker errors surface as a
/// snackbar, matching the stage screen's other daemon writes.
class StickerSpawnButton extends StatefulWidget {
  const StickerSpawnButton({
    super.key,
    required this.client,
    required this.onSpawn,
  });

  final DaemonClient client;

  /// Reports the chosen sticker id plus the requested lifespan (`null` =
  /// no expiry); the owner (stage screen) creates the placement so it can
  /// also react to drags and expiry from one place.
  final void Function(String stickerId, Duration? duration) onSpawn;

  @override
  State<StickerSpawnButton> createState() => _StickerSpawnButtonState();
}

/// Sentinel returned by the duration picker when the user picks "Until
/// removed", distinguishing an explicit no-expiry choice from dialog
/// cancellation (`null`).
final class _StickerForever {
  const _StickerForever();
}

class _StickerSpawnButtonState extends State<StickerSpawnButton> {
  bool _busy = false;

  Future<void> _pickAndSpawn() async {
    if (_busy) return;
    setState(() => _busy = true);
    try {
      final stickers = await widget.client.stickersList();
      if (!mounted) return;
      if (stickers.isEmpty) {
        showAppSnackbar(
          context,
          'No stickers yet; add one in the sticker manager.',
        );
        return;
      }
      final picked = await showDialog<StickerInfo>(
        context: context,
        builder: (context) => SimpleDialog(
          title: const Text('Spawn a sticker'),
          children: <Widget>[
            for (final sticker in stickers)
              SimpleDialogOption(
                key: ValueKey<String>('sticker-spawn-${sticker.id}'),
                onPressed: () => Navigator.of(context).pop(sticker),
                child: Text(sticker.name),
              ),
          ],
        ),
      );
      if (picked == null || !mounted) return;
      final durationChoice = await showDialog<Object>(
        context: context,
        builder: (context) => SimpleDialog(
          title: const Text('How long should it stay?'),
          children: <Widget>[
            SimpleDialogOption(
              key: const Key('sticker-duration-60'),
              onPressed: () =>
                  Navigator.of(context).pop<Object>(kStickerDefaultDuration),
              child: const Text('60 seconds'),
            ),
            SimpleDialogOption(
              key: const Key('sticker-duration-300'),
              onPressed: () => Navigator.of(
                context,
              ).pop<Object>(const Duration(seconds: 300)),
              child: const Text('5 minutes'),
            ),
            SimpleDialogOption(
              key: const Key('sticker-duration-none'),
              onPressed: () =>
                  Navigator.of(context).pop<Object>(const _StickerForever()),
              child: const Text('Until removed'),
            ),
          ],
        ),
      );
      if (durationChoice == null || !mounted) return;
      final duration = durationChoice is Duration ? durationChoice : null;
      widget.onSpawn(picked.id, duration);
    } on Object catch (error) {
      if (mounted) {
        showAppSnackbar(
          context,
          userSafeConnectionError(error, context: 'stickers.list'),
        );
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    return IconButton(
      key: const Key('sticker-spawn-button'),
      tooltip: 'Spawn sticker',
      icon: const Icon(Icons.sticky_note_2_outlined),
      onPressed: _busy ? null : _pickAndSpawn,
    );
  }
}
