// SPDX-License-Identifier: MIT

// Pure, fail-soft parsers for the daemon-backed model render settings
// (`settings/spine`, `settings/mmd`, `settings/live2d`,
// `settings/positioning`). Defaults and clamps mirror
// `AvatarModelSettingsEditor` and the `anima-core` settings structs; any
// missing or wrongly-typed value falls back to the daemon default instead
// of failing the load.

import '../../ui/model_stage.dart';

/// Placement of a model on the stage (`{x, y, scale}`).
class ModelPlacement {
  const ModelPlacement({
    required this.x,
    required this.y,
    required this.scale,
  });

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
  /// under `maxFps`/`live2dMaxFps` for the method-channel backend.
  final int maxFps;
}

/// The `settingsGet` section holding [kind]'s render options, or null for
/// kinds without one (VRM placement still comes from `positioning`).
String? settingsSectionForKind(ModelKind kind) => switch (kind) {
  ModelKind.spine => 'spine',
  ModelKind.mmd => 'mmd',
  ModelKind.live2d => 'live2d',
  _ => null,
};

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

/// Parse `settings/spine` + `settings/positioning` for [modelKey].
///
/// Placement precedence (R3): `positioning.models[modelKey]` wins, then
/// Spine's own `scalePos`, then identity.
ModelRenderConfig parseSpineOptions(
  Map<String, dynamic>? spineJson,
  Map<String, dynamic>? positioningJson, {
  String? modelKey,
}) {
  final maxFps = _clampInt(spineJson?['maxFps'], 0, 120, 0);
  final placementRaw =
      _positioningRaw(positioningJson, modelKey) ?? spineJson?['scalePos'];
  return ModelRenderConfig(
    nativeOptions: <String, dynamic>{
      'maxFps': maxFps,
      'renderScale': _clampDouble(spineJson?['renderScale'], 0.1, 4.0, 1.0),
      'mixDuration': _clampDouble(spineJson?['mixDuration'], 0.0, 60.0, 0.2),
      'animationSpeed': _clampDouble(
        spineJson?['animationSpeed'],
        0.0,
        16.0,
        1.0,
      ),
      'idleAnimationEnabled': _boolOr(
        spineJson?['idleAnimationEnabled'],
        true,
      ),
    },
    placement: ModelPlacement.parse(placementRaw),
    maxFps: maxFps,
  );
}

/// Parse `settings/mmd` + `settings/positioning` for [modelKey].
ModelRenderConfig parseMmdOptions(
  Map<String, dynamic>? mmdJson,
  Map<String, dynamic>? positioningJson, {
  String? modelKey,
}) {
  return ModelRenderConfig(
    nativeOptions: <String, dynamic>{
      'mmdIdleAnimationEnabled': _boolOr(
        mmdJson?['mmdIdleAnimationEnabled'],
        true,
      ),
      'mmdRenderScale': _clampDouble(mmdJson?['mmdRenderScale'], 0.1, 4.0, 1.0),
    },
    placement: ModelPlacement.parse(
      _positioningRaw(positioningJson, modelKey),
    ),
    maxFps: 0,
  );
}

/// Parse `settings/live2d` + `settings/positioning` for [modelKey].
ModelRenderConfig parseLive2dOptions(
  Map<String, dynamic>? live2dJson,
  Map<String, dynamic>? positioningJson, {
  String? modelKey,
}) {
  final maxFps = _clampInt(live2dJson?['live2dMaxFps'], 0, 120, 0);
  return ModelRenderConfig(
    nativeOptions: <String, dynamic>{
      'live2dDisableFocus': _boolOr(live2dJson?['live2dDisableFocus'], false),
      'live2dFollowSpeed': _clampDouble(
        live2dJson?['live2dFollowSpeed'],
        0.0,
        1.0,
        0.5,
      ),
      'live2dIdleAnimationEnabled': _boolOr(
        live2dJson?['live2dIdleAnimationEnabled'],
        true,
      ),
      'live2dAutoBlinkEnabled': _boolOr(
        live2dJson?['live2dAutoBlinkEnabled'],
        true,
      ),
      'live2dForceAutoBlinkEnabled': _boolOr(
        live2dJson?['live2dForceAutoBlinkEnabled'],
        false,
      ),
      'live2dShadowEnabled': _boolOr(
        live2dJson?['live2dShadowEnabled'],
        true,
      ),
      'live2dMaxFps': maxFps,
    },
    placement: ModelPlacement.parse(
      _positioningRaw(positioningJson, modelKey),
    ),
    maxFps: maxFps,
  );
}

/// Placement from `settings/positioning` alone (VRM has no render section
/// but still respects `positioning.models[modelKey]`).
ModelPlacement parseVrmPlacement(
  Map<String, dynamic>? positioningJson, {
  String? modelKey,
}) => ModelPlacement.parse(_positioningRaw(positioningJson, modelKey));

double _clampDouble(Object? value, double min, double max, double fallback) {
  if (value is num && value.isFinite) {
    return value.toDouble().clamp(min, max).toDouble();
  }
  return fallback;
}

int _clampInt(Object? value, int min, int max, int fallback) {
  if (value is num && value.isFinite) return value.toInt().clamp(min, max);
  return fallback;
}

bool _boolOr(Object? value, bool fallback) => value is bool ? value : fallback;
