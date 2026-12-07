// SPDX-License-Identifier: GPL-3.0-or-later

/// Pure value helpers for the persisted `settings/dating-sim` section.
///
/// Mirrors `DatingSimSettings` in `crates/anima-core/src/settings.rs`.
/// No widget, no transport, no state adapter: this library only reads and
/// copies maps, so it cannot write to the daemon on its own.
library;

/// Value-free error text. Raw field values are never echoed back, so a
/// hand-edited blob cannot leak secrets or confuse the user.
const String datingSimInvalidValuesError =
    'Dating sim settings contain invalid values. Check each field and try again.';

/// Every field the daemon persists, in camelCase wire spelling.
const List<String> datingSimPersistedKeys = <String>[
  'intimacyGating',
  'autoTicks',
  'branchingChoices',
  'lightningRounds',
  'inlineCaption',
  'contextDepth',
  'gameMode',
  'showChoiceWeights',
  'maxScore',
  'maxTurns',
  'sceneryRoute',
];

/// Serde defaults for legacy blobs that omit a field.
const Map<String, dynamic> datingSimDefaults = <String, dynamic>{
  'intimacyGating': true,
  'autoTicks': true,
  'branchingChoices': true,
  'lightningRounds': false,
  'inlineCaption': true,
  'contextDepth': 6,
  'gameMode': 'goal_driven',
  'showChoiceWeights': false,
  'maxScore': 15,
  'maxTurns': 18,
  'sceneryRoute': 'inherit',
};

const Set<String> datingSimGameModes = <String>{
  'open_ended',
  'goal_driven',
};

const Set<String> datingSimSceneryRoutes = <String>{
  'background',
  'widget',
  'bg_widget',
  'inherit',
};

/// Outcome of checking a dating-sim draft before it is PATCHed.
class DatingSimValidation {
  const DatingSimValidation._(this.error);

  /// A sanitized message when invalid, or `null` when the draft is safe.
  final String? error;

  bool get isValid => error == null;

  static const DatingSimValidation valid = DatingSimValidation._(null);
  static const DatingSimValidation invalid = DatingSimValidation._(
    datingSimInvalidValuesError,
  );
}

/// Fail closed on any *present* field that cannot deserialize into
/// `DatingSimSettings`. Absent fields are left to the daemon's serde defaults.
DatingSimValidation validateDatingSim(Map<String, dynamic> values) {
  for (final key in datingSimPersistedKeys) {
    if (!values.containsKey(key)) continue;
    final value = values[key];
    switch (key) {
      case 'intimacyGating':
      case 'autoTicks':
      case 'branchingChoices':
      case 'lightningRounds':
      case 'inlineCaption':
      case 'showChoiceWeights':
        if (value is! bool) return DatingSimValidation.invalid;
      case 'contextDepth':
      case 'maxScore':
      case 'maxTurns':
        if (value is! int) return DatingSimValidation.invalid;
      case 'gameMode':
        if (value is! String || !datingSimGameModes.contains(value)) {
          return DatingSimValidation.invalid;
        }
      case 'sceneryRoute':
        if (value is! String || !datingSimSceneryRoutes.contains(value)) {
          return DatingSimValidation.invalid;
        }
    }
  }
  return DatingSimValidation.valid;
}

/// Fill only absent persisted fields with daemon defaults. Present values —
/// valid or not — are copied unchanged so [validateDatingSim] still fails
/// closed, and unknown keys survive the round-trip untouched.
Map<String, dynamic> normalizeDatingSim(Map<String, dynamic> values) {
  final result = Map<String, dynamic>.from(values);
  for (final entry in datingSimDefaults.entries) {
    if (result.containsKey(entry.key)) continue;
    final value = entry.value;
    result[entry.key] = value is Map ? Map<String, dynamic>.from(value) : value;
  }
  return result;
}