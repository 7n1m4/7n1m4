// SPDX-License-Identifier: MIT

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'captions_values.dart';

final _percentFormatters = <TextInputFormatter>[
  FilteringTextInputFormatter.allow(RegExp(r'[0-9.]')),
];

/// Display fallbacks never replace the draft that Settings validates on Save.
/// Only a new clean load changes [generation] and resets the numeric inputs.
List<Widget> captionFields({
  required Map<String, dynamic> values,
  required bool enabled,
  required int generation,
  required String Function(double) formatNumber,
  required void Function(String key, Object? value) onChanged,
  required void Function(String axis, double value) onOffsetChanged,
}) {
  Widget toggle(String key, Text title) {
    final value = values[key];
    return SwitchListTile(
      contentPadding: EdgeInsets.zero,
      value: value is bool ? value : captionsDefaults[key] as bool,
      onChanged: enabled ? (next) => onChanged(key, next) : null,
      title: title,
    );
  }

  Widget choice(
    String key,
    Set<String> allowed,
    InputDecoration decoration,
    List<DropdownMenuItem<String>> items,
  ) {
    final value = values[key];
    return DropdownButtonFormField<String>(
      initialValue: value is String && allowed.contains(value)
          ? value
          : captionsDefaults[key] as String,
      decoration: decoration,
      items: items,
      onChanged: enabled ? (next) => onChanged(key, next) : null,
    );
  }

  Widget number(
    String label,
    Object? value,
    double fallback,
    ValueChanged<double> edit, {
    bool signed = false,
  }) => KeyedSubtree(
    key: ValueKey<String>('$label-$generation'),
    child: TextFormField(
      key: ValueKey<String>(label),
      enabled: enabled,
      initialValue: formatNumber(
        value is num && value.isFinite ? value.toDouble() : fallback,
      ),
      keyboardType: signed
          ? const TextInputType.numberWithOptions(signed: true, decimal: true)
          : TextInputType.number,
      inputFormatters: signed ? null : _percentFormatters,
      decoration: InputDecoration(labelText: label),
      onChanged: (text) {
        final parsed = double.tryParse(text);
        if (parsed != null) edit(parsed);
      },
    ),
  );

  Widget percent(String key, String label, {double min = 0, double max = 100}) {
    final value = values[key];
    return number(label, value, min, (parsed) {
      if (parsed != value) onChanged(key, parsed.clamp(min, max));
    });
  }

  final offset = values['headTetheredCaptionOffset'];
  final reset = values['resetTrigger'];
  return <Widget>[
    toggle('enabled', const Text('Show captions')),
    percent('fontSize', 'Font size (%)', min: 50, max: 200),
    percent('opacity', 'Opacity (%)'),
    choice(
      'docking',
      captionsDockingValues,
      const InputDecoration(labelText: 'Docking'),
      const <DropdownMenuItem<String>>[
        DropdownMenuItem(value: 'top', child: Text('Top')),
        DropdownMenuItem(value: 'bottom', child: Text('Bottom')),
        DropdownMenuItem(value: 'head', child: Text('Head (bottom alias)')),
        DropdownMenuItem(value: 'none', child: Text('Hidden')),
      ],
    ),
    toggle('followStageVisibility', const Text('Follow stage visibility')),
    toggle('followStagePosition', const Text('Follow stage position')),
    choice(
      'layoutMode',
      captionsLayoutModes,
      const InputDecoration(labelText: 'Layout mode'),
      const <DropdownMenuItem<String>>[
        DropdownMenuItem(value: 'single', child: Text('Active sentence only')),
        DropdownMenuItem(value: 'multi', child: Text('Full dialog block')),
      ],
    ),
    toggle(
      'headTetheredCaptionEnabled',
      const Text('In-scene head-tethered caption (Live2D)'),
    ),
    percent('headTetheredCaptionFollowStrength', 'Head tether strength (%)'),
    for (final axis in const ['x', 'y'])
      number(
        'Head offset $axis (px)',
        offset is Map ? offset[axis] : null,
        axis == 'x' ? 0 : -15,
        (parsed) {
          if (parsed.isFinite) onOffsetChanged(axis, parsed);
        },
        signed: true,
      ),
    Align(
      alignment: Alignment.centerLeft,
      child: TextButton(
        onPressed: enabled
            ? () => onChanged('resetTrigger', (reset is int ? reset : 0) + 1)
            : null,
        child: const Text('Reset caption panel'),
      ),
    ),
  ];
}
