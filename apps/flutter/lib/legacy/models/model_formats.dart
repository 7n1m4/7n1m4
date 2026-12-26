// SPDX-License-Identifier: MIT

import 'package:material_ui/material_ui.dart';

/// The settings section both display-model editors read and write.
const String kStageModelSection = 'stage-model';

/// Declaration order and names are also the picker order and chip key suffixes.
enum ModelFormatGroup {
  vrm('VRM', 'VRM (3D)', Icons.view_in_ar_outlined),
  live2d('Live2D', 'Live2D (2D)', Icons.face_outlined),
  spine('Spine', 'Spine (2D)', Icons.animation_outlined),
  mmd('MMD', 'MMD', Icons.music_note_outlined);

  const ModelFormatGroup(this.label, this.exploreLabel, this.icon);

  final String label;
  final String exploreLabel;
  final IconData icon;

  static ModelFormatGroup? fromWire(String format) {
    final wire = format.toLowerCase();
    if (wire.startsWith('vrm')) return vrm;
    if (wire.contains('live2d')) return live2d;
    if (wire.contains('spine')) return spine;
    if (wire == 'mmd' || wire.contains('pmx') || wire.contains('pmd')) {
      return mmd;
    }
    return null;
  }
}

Widget modelFormatFilters({
  required bool explore,
  required ModelFormatGroup? selected,
  required ValueChanged<ModelFormatGroup?> onSelected,
}) {
  final prefix = explore ? 'explore' : 'display';
  return Wrap(
    spacing: 8,
    children: <Widget>[
      for (final group in const <ModelFormatGroup?>[
        null,
        ...ModelFormatGroup.values,
      ])
        ChoiceChip(
          key: ValueKey<String>('$prefix-filter-${group?.name ?? 'all'}'),
          label: Text(
            explore ? group?.exploreLabel ?? 'All Formats' : group?.label ?? 'All',
          ),
          selected: selected == group,
          onSelected: (_) => onSelected(group),
        ),
    ],
  );
}
