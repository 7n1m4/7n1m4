// SPDX-License-Identifier: MIT

import 'package:material_ui/material_ui.dart';

/// The legacy Settings screen owns these controllers for its whole lifetime.
/// The section draft, not the displayed text, remains the source for Save.
final class UserProfileEditor {
  final _fields = [
    _Field('name', 'Display name'),
    _Field('description', 'Description', maxLines: 3),
    _Field('prompt', 'Extra prompt', maxLines: 3),
    _Field('voiceProfileId', 'Voice profile id', suffix: 'voice-profile-id'),
  ];

  /// Display a clean draft, or clear the fields when the section is unavailable.
  /// Showing a malformed value as empty must not replace it in the draft.
  void display(Map<String, dynamic> values) {
    for (final field in _fields) {
      final value = values[field.name];
      field.controller.text = value is String ? value : '';
    }
  }

  List<Widget> fields({
    required bool enabled,
    required void Function(String key, String text) onChanged,
  }) => [
    for (final field in _fields)
      TextField(
        key: field.key,
        enabled: enabled,
        controller: field.controller,
        maxLines: field.maxLines,
        decoration: field.decoration,
        onChanged: (text) => onChanged(field.name, text),
      ),
  ];

  void dispose() {
    for (final field in _fields) {
      field.controller.dispose();
    }
  }
}

final class _Field {
  _Field(this.name, String label, {this.maxLines = 1, String? suffix})
    : key = Key('user-profile-${suffix ?? name}'),
      decoration = InputDecoration(labelText: label);

  final String name;
  final Key key;
  final int maxLines;
  final InputDecoration decoration;
  final controller = TextEditingController();
}
