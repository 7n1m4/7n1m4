// SPDX-License-Identifier: MIT

// Head-tethered caption plank for the Flutter stage. Behavior ported from
// the deleted Vue reference (`packages/stage-ui/src/components/scenes/
// HeadTetheredCaption.vue`, web-death C3 `f40c2d277`, +
// `packages/stage-shared/src/utils/caption-perspective.ts`, web-death C3
// `f40c2d277`): the active sentence rides a plank anchored
// above the model's head, sub-chunked at clause boundaries and paced at a
// reading speed, with a fake-perspective squash/skew from the head pose.
//
// No native renderer on this client reports a head pose or model bounds
// yet (`model_backend.dart` exposes only load/lip-sync/emotion/ambient),
// so [ModelHeadAnchor] is a client-local value a shell may supply; the
// default anchor is the top-center of the stage surface, where a
// full-bleed model head sits. The plank follows pose only when an anchor
// carries one. Nothing here reads or writes daemon state.

import 'dart:async';

import 'package:material_ui/material_ui.dart';

import 'stage_overlay_state.dart';

/// Where the live model's head sits in stage coordinates, plus its pose.
///
/// Supplied by the stage shell when a renderer can report it; absent one,
/// the plank anchors to the top-center of the surface with a flat pose.
class ModelHeadAnchor {
  const ModelHeadAnchor({
    required this.position,
    this.yaw = 0,
    this.pitch = 0,
    this.roll = 0,
  });

  /// Head anchor in stage pixels.
  final Offset position;

  /// Head yaw/pitch/roll, each clamped to `[-1, 1]` by the producer.
  final double yaw;
  final double pitch;
  final double roll;
}

/// The plank transform for one [ModelHeadAnchor] under [style].
///
/// Port of `poseToCaptionTransform` (`caption-perspective.ts`): yaw
/// squashes and shears X, pitch grows Y slightly and counter-shears Y,
/// roll rotates; strength 0 collapses to anchor + offset, flat.
({Offset position, double scaleX, double scaleY, double skewX, double skewY, double angle})
captionPlankTransform(ModelHeadAnchor anchor, StageCaptionStyle style) {
  final strength = (style.headFollowStrength.clamp(0, 100) / 100);
  final origin = anchor.position +
      Offset(style.headOffsetX, style.headOffsetY);
  if (strength <= 0) {
    return (
      position: origin,
      scaleX: 1,
      scaleY: 1,
      skewX: 0,
      skewY: 0,
      angle: 0,
    );
  }
  double unit(double value) =>
      value.isFinite ? value.clamp(-1.0, 1.0) : 0;
  final yaw = unit(anchor.yaw);
  final pitch = unit(anchor.pitch);
  final roll = unit(anchor.roll);
  return (
    position: origin,
    scaleX: 1 - yaw.abs() * 0.18 * strength,
    scaleY: 1 + pitch.abs() * 0.04 * strength,
    skewX: yaw * 0.10 * strength,
    skewY: -pitch * 0.04 * strength,
    angle: roll * 0.35 * strength,
  );
}

final RegExp _clauseSplit = RegExp(r'(?<=[.,!?;—~:])\s+');
final RegExp _words = RegExp(r'\s+');

/// Sub-chunk a long active segment into bite-sized phrases (max ~80 chars)
/// at clause boundaries, so the plank stays compact. Port of
/// `subChunkText` (`caption-sentiment.ts`).
List<String> subChunkCaptionText(String text, {int maxChars = 80}) {
  final trimmed = text.trim();
  if (trimmed.isEmpty) return const <String>[];
  final limit = maxChars < 1 ? 1 : maxChars;
  if (trimmed.length <= limit) return <String>[trimmed];

  final chunks = <String>[];
  var current = '';
  void appendPiece(String piece) {
    if (piece.isEmpty) return;
    final joined = current.isEmpty ? piece : '$current $piece';
    if (joined.length <= limit) {
      current = joined;
    } else {
      if (current.isNotEmpty) chunks.add(current);
      current = piece;
    }
  }

  void offer(String piece) {
    if (piece.isEmpty) return;
    if (piece.length <= limit) {
      appendPiece(piece);
      return;
    }
    for (final word in piece.split(_words)) {
      if (word.isEmpty) continue;
      if (word.length <= limit) {
        appendPiece(word);
      } else {
        for (var start = 0; start < word.length; start += limit) {
          final end = start + limit > word.length ? word.length : start + limit;
          appendPiece(word.substring(start, end));
        }
      }
    }
  }

  for (final clause in trimmed.split(_clauseSplit)) {
    offer(clause);
  }
  if (current.isNotEmpty) chunks.add(current);
  return chunks.isEmpty ? <String>[trimmed] : chunks;
}


/// The head-tethered caption plank: renders the snapshot's active segment
/// above the head anchor, paced sub-chunk by sub-chunk like the Vue host.
/// Pure with respect to daemon state; [anchor] is the only input beyond
/// [caption] and [style].
class HeadTetheredCaption extends StatefulWidget {
  const HeadTetheredCaption({
    super.key,
    required this.caption,
    required this.style,
    this.anchor,
  });

  final StageCaptionSnapshot caption;
  final StageCaptionStyle style;

  /// Live head anchor; null anchors to the top-center of the surface.
  final ModelHeadAnchor? anchor;

  @override
  State<HeadTetheredCaption> createState() => _HeadTetheredCaptionState();
}

class _HeadTetheredCaptionState extends State<HeadTetheredCaption> {
  Timer? _pacer;
  String _segmentText = '';
  int _chunkIndex = 0;
  List<String> _chunks = const <String>[];

  String get _activeText {
    for (final segment in widget.caption.segments) {
      if (segment.isActive) return segment.text;
    }
    if (widget.caption.segments.isNotEmpty) {
      return widget.caption.segments.first.text;
    }
    return widget.caption.speakerText;
  }

  String? get _activeColor {
    for (final segment in widget.caption.segments) {
      if (segment.isActive && segment.color.isNotEmpty) return segment.color;
    }
    return null;
  }

  String? get _shownChunk =>
      _chunkIndex < _chunks.length ? _chunks[_chunkIndex] : null;

  @override
  void initState() {
    super.initState();
    _syncChunks();
  }

  @override
  void didUpdateWidget(HeadTetheredCaption oldWidget) {
    super.didUpdateWidget(oldWidget);
    _syncChunks();
  }

  @override
  void dispose() {
    _pacer?.cancel();
    super.dispose();
  }

  /// Restart the reading-pace ticker whenever the active segment changes;
  /// identical text keeps its chunk and timer (the Vue falsy-payload rule).
  void _syncChunks() {
    final text = _activeText.trim();
    if (text == _segmentText && _shownChunk != null) return;
    _pacer?.cancel();
    _segmentText = text;
    _chunks = subChunkCaptionText(text);
    _chunkIndex = 0;
    if (_chunks.length > 1) _scheduleNext();
  }

  void _scheduleNext() {
    final current = _shownChunk ?? '';
    // ~16 chars/sec, min 1.5s (Vue `startPacingSubChunks`).
    final ms = current.length * 1000 ~/ 16;
    _pacer = Timer(Duration(milliseconds: ms < 1500 ? 1500 : ms), () {
      if (!mounted) return;
      setState(() => _chunkIndex++);
      if (_chunkIndex < _chunks.length - 1) _scheduleNext();
    });
  }


  @override
  Widget build(BuildContext context) {
    final style = widget.style;
    if (!style.showsHeadPlank || widget.caption.isEmpty) {
      return const SizedBox.shrink();
    }
    final text = (_segmentText.isNotEmpty
            ? _segmentText
            : _activeText)
        .trim();
    if (text.isEmpty) return const SizedBox.shrink();
    final chunk = _shownChunk ?? text;
    if (chunk.trim().isEmpty) return const SizedBox.shrink();

    final scheme = Theme.of(context).colorScheme;
    final accent = _activeColor == null ? null : _parseAccent(_activeColor!);
    final bar = Container(
      constraints: const BoxConstraints(maxWidth: 300),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      decoration: BoxDecoration(
        color: scheme.scrim.withValues(alpha: style.alpha * 0.85),
        borderRadius: BorderRadius.circular(12),
        border: Border.all(
          color: scheme.onSurface.withValues(alpha: style.alpha * 0.12),
        ),
      ),
      child: Text(
        chunk,
        textAlign: TextAlign.center,
        style: (Theme.of(context).textTheme.bodyLarge ??
                const TextStyle())
            .copyWith(
          color: accent ?? scheme.onPrimary,
          fontWeight: FontWeight.w600,
          height: 1.35,
        ),
      ),
    );

    return LayoutBuilder(
      builder: (context, constraints) {
        final transform = captionPlankTransform(
          widget.anchor ??
              ModelHeadAnchor(
                position: Offset(constraints.maxWidth / 2, 0),
              ),
          style,
        );
        // Clamp like the Vue adapter: half the plank width + margin keeps
        // the body on screen; the top edge never goes above the surface.
        const halfWidth = 150.0;
        const margin = 12.0;
        const minX = halfWidth + margin;
        final maxX = constraints.maxWidth - halfWidth - margin > minX
            ? constraints.maxWidth - halfWidth - margin
            : minX;
        final x = transform.position.dx.clamp(minX, maxX);
        final y = transform.position.dy < margin
            ? margin
            : transform.position.dy;
        return Stack(
          fit: StackFit.expand,
          children: <Widget>[
            Positioned(
              left: x - halfWidth,
              top: y,
              width: halfWidth * 2,
              child: Transform(
                transform: Matrix4.identity()
                  ..translateByDouble(halfWidth, 0, 0, 1)
                  ..scaleByDouble(
                    transform.scaleX * style.scale,
                    transform.scaleY * style.scale,
                    1,
                    1,
                  )
                  ..rotateZ(transform.angle)
                  ..multiply(Matrix4.rotationY(0))
                  ..setEntry(0, 2, 0)
                  ..setEntry(0, 1, transform.skewX)
                  ..setEntry(1, 0, transform.skewY)
                  ..translateByDouble(-halfWidth, 0, 0, 1),
                alignment: Alignment.topCenter,
                child: bar,
              ),
            ),
          ],
        );
      },
    );
  }

  static Color? _parseAccent(String value) {
    var hex = value.trim();
    if (hex.startsWith('#')) hex = hex.substring(1);
    if (hex.length != 6 && hex.length != 8) return null;
    final parsed = int.tryParse(hex, radix: 16);
    if (parsed == null) return null;
    return Color(hex.length == 6 ? 0xFF000000 | parsed : parsed);
  }
}
