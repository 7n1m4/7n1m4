// SPDX-License-Identifier: MIT

// Caption/subtitle overlay for the Flutter stage. Behavior ported from the
// deleted Vue reference (`packages/stage-ui/src/components/scenes/CaptionPanel.vue`,
// web-death C3, `f40c2d277`):
// speaker nameplate, sentence-sync segments with an active accent, a
// top/bottom docking edge, opacity and font-scale from the daemon's
// `captions` settings section. The `head` docking edge and the
// head-tethered switch render the in-scene plank instead
// (`head_tethered_caption.dart`); this bar never stands in for it.
//
// The widget is pure: it renders a [StageCaptionSnapshot] and never reads or
// writes daemon state.

import 'package:material_ui/material_ui.dart';

import '../../features/stage/stage_overlay_state.dart';

/// The stage caption/subtitle overlay.
class StageCaptionOverlay extends StatelessWidget {
  const StageCaptionOverlay({
    super.key,
    required this.caption,
    this.style = const StageCaptionStyle(),
    this.alignment = Alignment.bottomCenter,
    this.padding = const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
  });

  final StageCaptionSnapshot caption;
  final StageCaptionStyle style;
  final Alignment alignment;
  final EdgeInsets padding;

  @override
  Widget build(BuildContext context) {
    if (!style.isVisible || style.isHead) return const SizedBox.shrink();
    final segments = caption.segments;
    final speaker = caption.speakerText;
    if (segments.isEmpty
        ? speaker.trim().isEmpty
        : segments.every((segment) => segment.text.trim().isEmpty)) {
      return const SizedBox.shrink();
    }
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final body = (theme.textTheme.bodyLarge ?? const TextStyle()).copyWith(
      color: scheme.onPrimary,
      height: 1.35,
      fontWeight: segments.isEmpty ? null : FontWeight.w500,
    );

    final bar = Container(
      padding: padding,
      decoration: style.decoration(scheme),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          if (speaker.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(bottom: 2),
              child: Text(
                speaker,
                style: theme.textTheme.labelMedium?.copyWith(
                  color: scheme.onPrimary,
                  fontWeight: FontWeight.w600,
                ),
              ),
            ),
          if (segments.isEmpty) Text(speaker, style: body),
          for (final segment in segments)
            Text(
              segment.text,
              style: segment.isActive
                  ? body.copyWith(
                      color: segment.accent,
                      fontWeight: FontWeight.w700,
                    )
                  : body,
            ),
        ],
      ),
    );

    return Align(
      alignment: style.isTop ? Alignment.topCenter : alignment,
      child: Padding(
        padding: const EdgeInsets.all(8),
        child: Transform.scale(
          scale: style.scale,
          alignment: style.isTop ? Alignment.topCenter : Alignment.bottomCenter,
          child: bar,
        ),
      ),
    );
  }
}
