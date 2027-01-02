// SPDX-License-Identifier: MIT

// Pure, fail-soft parsers for the daemon-backed model render settings
// (`settings/positioning`; the retired `settings/spine`, `settings/mmd` and
// `settings/live2d` sections are gone). Defaults and clamps mirror
// `AvatarModelSettingsEditor` and the `anima-core` settings structs; any
// missing or wrongly-typed value falls back to the daemon default instead
// of failing the load.

import '../../ui/model_stage.dart';

/// Placement of a model on the stage (`{x, y, scale}`).
class ModelPlacement {
  const ModelPlacement({required this.x, required this.y, required this.scale});

  /// No offset, unit scale.
  const ModelPlacement.identity() : x = 0, y = 0, scale = 1.0;

  final double x;
  final double y;
  final double scale;

  bool get isIdentity => x == 0 && y == 0 && scale == 1.0;

  /// Parse a raw placement map, clamping each axis independently.
  /// Non-map input and non-finite/non-numeric axes fall back to identity
  /// values for that axis.
  static ModelPlacement parse(Object? raw) {
    if (raw is! Map) return const ModelPlacement.identity();
    return ModelPlacement(
      x: _clampDouble(raw['x'], -100000, 100000, 0),
      y: _clampDouble(raw['y'], -100000, 100000, 0),
      scale: _clampDouble(raw['scale'], 0.1, 8.0, 1.0),
    );
  }

  @override
  bool operator ==(Object other) =>
      other is ModelPlacement &&
      other.x == x &&
      other.y == y &&
      other.scale == scale;

  @override
  int get hashCode => Object.hash(x, y, scale);

  @override
  String toString() => 'ModelPlacement(x: $x, y: $y, scale: $scale)';
}

/// Resolved native render options plus the Flutter-side placement for one
/// model kind.
class ModelRenderConfig {
  const ModelRenderConfig({
    required this.nativeOptions,
    required this.placement,
    required this.maxFps,
  });

  /// Clamped options forwarded to the native backend (empty for kinds with
  /// no native render knobs, e.g. VRM).
  final Map<String, dynamic> nativeOptions;

  /// Stage placement applied by the Flutter surface via `Transform`.
  final ModelPlacement placement;

  /// Frame-rate cap (`0` = unlimited); also carried inside [nativeOptions]
  /// under `maxFps` for the method-channel backend.
  final int maxFps;
}

/// The `settingsGet` section holding [kind]'s render options, or null for
/// kinds without one. VRM has no render section; its placement comes from
/// `positioning`.
String? settingsSectionForKind(ModelKind kind) => null;

Object? _positioningRaw(
  Map<String, dynamic>? positioningJson,
  String? modelKey,
) {
  if (positioningJson == null || modelKey == null) return null;
  final models = positioningJson['models'];
  if (models is! Map) return null;
  final candidate = models[modelKey];
  return candidate is Map ? candidate : null;
}

ModelPlacement _parsePlacement(Map<String, dynamic>? json, String? modelKey) =>
    ModelPlacement.parse(_positioningRaw(json, modelKey));

/// Placement from `settings/positioning` alone (VRM has no render section
/// but still respects `positioning.models[modelKey]`).
ModelPlacement parseVrmPlacement(
  Map<String, dynamic>? positioningJson, {
  String? modelKey,
}) => _parsePlacement(positioningJson, modelKey);

double _clampDouble(Object? value, double min, double max, double fallback) {
  if (value is num && value.isFinite) {
    return value.toDouble().clamp(min, max).toDouble();
  }
  return fallback;
}
