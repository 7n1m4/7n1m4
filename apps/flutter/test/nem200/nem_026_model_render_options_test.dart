// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/model_render_options.dart';
import 'package:anima_control/ui/model_stage.dart';

void main() {
  test('settingsSectionForKind covers every ModelKind', () {
    expect(settingsSectionForKind(ModelKind.spine), 'spine');
    expect(settingsSectionForKind(ModelKind.mmd), 'mmd');
    expect(settingsSectionForKind(ModelKind.live2d), 'live2d');
    expect(settingsSectionForKind(ModelKind.vrm), isNull);
    expect(settingsSectionForKind(ModelKind.tachie), isNull);
    expect(settingsSectionForKind(ModelKind.none), isNull);
  });

  test('ModelPlacement.parse handles null, non-map, and invalid axes', () {
    expect(ModelPlacement.parse(null), const ModelPlacement.identity());
    expect(ModelPlacement.parse('not a map'), const ModelPlacement.identity());
    expect(ModelPlacement.parse(42), const ModelPlacement.identity());

    // Non-finite numbers fall back to identity per axis.
    expect(
      ModelPlacement.parse({'x': double.nan, 'y': double.infinity, 'scale': double.negativeInfinity}),
      const ModelPlacement.identity(),
    );

    // Non-numeric axes fall back to identity per axis while valid axes parse.
    expect(
      ModelPlacement.parse({'x': 'nope', 'y': true, 'scale': []}),
      const ModelPlacement(x: 0, y: 0, scale: 1.0),
    );

    // Clamping applies independently per axis.
    expect(
      ModelPlacement.parse({'x': -1e9, 'y': 1e9, 'scale': 0.01}),
      const ModelPlacement(x: -100000, y: 100000, scale: 0.1),
    );
    expect(
      ModelPlacement.parse({'x': 5.5, 'y': -3.25, 'scale': 2.5}),
      const ModelPlacement(x: 5.5, y: -3.25, scale: 2.5),
    );
    expect(
      ModelPlacement.parse({'scale': 9}),
      const ModelPlacement(x: 0, y: 0, scale: 8.0),
    );

    // Integer literals are accepted as num.
    expect(
      ModelPlacement.parse({'x': 1, 'y': 2, 'scale': 3}),
      const ModelPlacement(x: 1, y: 2, scale: 3.0),
    );
  });

  test('parseSpineOptions defaults, clamps, and rejects bad values', () {
    // All missing -> daemon defaults.
    final def = parseSpineOptions(null, null);
    expect(def.maxFps, 0);
    expect(def.nativeOptions, <String, dynamic>{
      'maxFps': 0,
      'renderScale': 1.0,
      'mixDuration': 0.2,
      'animationSpeed': 1.0,
      'idleAnimationEnabled': true,
    });
    expect(def.placement, const ModelPlacement.identity());

    // Out-of-range values clamp; wrong types fall back.
    final cfg = parseSpineOptions({
      'maxFps': -5,
      'renderScale': 999,
      'mixDuration': -1,
      'animationSpeed': 100,
      'idleAnimationEnabled': 'yes',
    }, null);
    expect(cfg.maxFps, 0);
    expect(cfg.nativeOptions['maxFps'], 0);
    expect(cfg.nativeOptions['renderScale'], 4.0);
    expect(cfg.nativeOptions['mixDuration'], 0.0);
    expect(cfg.nativeOptions['animationSpeed'], 16.0);
    expect(cfg.nativeOptions['idleAnimationEnabled'], true);

    // Int clamp upper bound.
    final hiFps = parseSpineOptions({'maxFps': 250}, null);
    expect(hiFps.maxFps, 120);
    expect(hiFps.nativeOptions['maxFps'], 120);

    // Positioning models[modelKey] wins over spine scalePos.
    final positioned = parseSpineOptions(
      {'scalePos': {'x': 1, 'y': 2, 'scale': 3}},
      {'models': {'hero': {'x': 9, 'y': 8, 'scale': 7}}},
      modelKey: 'hero',
    );
    expect(positioned.placement, const ModelPlacement(x: 9, y: 8, scale: 7));

    // Without modelKey, spine scalePos applies.
    final scaled = parseSpineOptions(
      {'scalePos': {'x': 1, 'y': 2, 'scale': 3}},
      {'models': {'other': {'x': 9}}},
    );
    expect(scaled.placement, const ModelPlacement(x: 1, y: 2, scale: 3));

    // Non-map scalePos falls back to identity.
    final badPos = parseSpineOptions(
      {'scalePos': 'not a map'},
      {'models': {'hero': {'x': 'nope'}}},
      modelKey: 'hero',
    );
    expect(badPos.placement, const ModelPlacement.identity());
  });

  test('parseMmdOptions defaults and clamps', () {
    final cfg = parseMmdOptions(null, null);
    expect(cfg.maxFps, 0);
    expect(cfg.nativeOptions['mmdIdleAnimationEnabled'], true);
    expect(cfg.nativeOptions['mmdRenderScale'], 1.0);
    expect(cfg.placement, const ModelPlacement.identity());

    final out = parseMmdOptions({
      'mmdIdleAnimationEnabled': 1,
      'mmdRenderScale': 0.01,
    }, null);
    expect(out.nativeOptions['mmdIdleAnimationEnabled'], true);
    expect(out.nativeOptions['mmdRenderScale'], 0.1);

    final hi = parseMmdOptions({'mmdRenderScale': 10}, null);
    expect(hi.nativeOptions['mmdRenderScale'], 4.0);

    // Positioning applies; missing modelKey -> identity placement.
    final pos = parseMmdOptions(
      null,
      {'models': {'a': {'x': 1, 'y': 2, 'scale': 3}}},
      modelKey: 'a',
    );
    expect(pos.placement, const ModelPlacement(x: 1, y: 2, scale: 3));

    final none = parseMmdOptions(null, {'models': {'a': {'x': 1}}});
    expect(none.placement, const ModelPlacement.identity());
  });

  test('parseLive2dOptions defaults, clamps, and rejects bad values', () {
    final cfg = parseLive2dOptions(null, null);
    expect(cfg.maxFps, 0);
    expect(cfg.nativeOptions['live2dDisableFocus'], false);
    expect(cfg.nativeOptions['live2dFollowSpeed'], 0.5);
    expect(cfg.nativeOptions['live2dIdleAnimationEnabled'], true);
    expect(cfg.nativeOptions['live2dAutoBlinkEnabled'], true);
    expect(cfg.nativeOptions['live2dForceAutoBlinkEnabled'], false);
    expect(cfg.nativeOptions['live2dShadowEnabled'], true);
    expect(cfg.nativeOptions['live2dMaxFps'], 0);
    expect(cfg.placement, const ModelPlacement.identity());

    final out = parseLive2dOptions({
      'live2dDisableFocus': 'yes',
      'live2dFollowSpeed': 2,
      'live2dIdleAnimationEnabled': 0,
      'live2dAutoBlinkEnabled': null,
      'live2dForceAutoBlinkEnabled': 1,
      'live2dShadowEnabled': 'no',
      'live2dMaxFps': -10,
    }, null);
    expect(out.nativeOptions['live2dDisableFocus'], false);
    expect(out.nativeOptions['live2dFollowSpeed'], 1.0);
    expect(out.nativeOptions['live2dIdleAnimationEnabled'], true);
    expect(out.nativeOptions['live2dAutoBlinkEnabled'], true);
    expect(out.nativeOptions['live2dForceAutoBlinkEnabled'], false);
    expect(out.nativeOptions['live2dShadowEnabled'], true);
    expect(out.maxFps, 0);
    expect(out.nativeOptions['live2dMaxFps'], 0);

    final hiFps = parseLive2dOptions({'live2dMaxFps': 500}, null);
    expect(hiFps.maxFps, 120);
    expect(hiFps.nativeOptions['live2dMaxFps'], 120);

    final pos = parseLive2dOptions(
      null,
      {'models': {'m': {'x': -4, 'y': 4, 'scale': 2}}},
      modelKey: 'm',
    );
    expect(pos.placement, const ModelPlacement(x: -4, y: 4, scale: 2));
  });

  test('parseVrmPlacement defaults and reads positioning models', () {
    expect(parseVrmPlacement(null), const ModelPlacement.identity());
    expect(parseVrmPlacement(null, modelKey: 'k'), const ModelPlacement.identity());
    expect(parseVrmPlacement({'models': {}}), const ModelPlacement.identity());
    expect(parseVrmPlacement({'models': {'k': 'nope'}}), const ModelPlacement.identity());
    expect(
      parseVrmPlacement({'models': {'k': {'x': 1.5, 'y': -2.5, 'scale': 0.5}}}, modelKey: 'k'),
      const ModelPlacement(x: 1.5, y: -2.5, scale: 0.5),
    );
    // Other keys are ignored.
    expect(
      parseVrmPlacement({'models': {'other': {'x': 9}}}, modelKey: 'k'),
      const ModelPlacement.identity(),
    );
  });

  test('ModelRenderConfig equality and hashCode reflect all fields', () {
    const a = ModelRenderConfig(
      nativeOptions: {'maxFps': 0},
      placement: ModelPlacement.identity(),
      maxFps: 0,
    );
    const b = ModelRenderConfig(
      nativeOptions: {'maxFps': 0},
      placement: ModelPlacement.identity(),
      maxFps: 0,
    );
    const c = ModelRenderConfig(
      nativeOptions: {'maxFps': 1},
      placement: ModelPlacement.identity(),
      maxFps: 0,
    );
    const d = ModelRenderConfig(
      nativeOptions: {'maxFps': 0},
      placement: ModelPlacement(x: 1, y: 2, scale: 3),
      maxFps: 0,
    );
    const e = ModelRenderConfig(
      nativeOptions: {'maxFps': 0},
      placement: ModelPlacement.identity(),
      maxFps: 1,
    );

    expect(a, b);
    expect(a.hashCode, b.hashCode);
    expect(a == c, isFalse);
    expect(a == d, isFalse);
    expect(a == e, isFalse);
    expect(a != c, isTrue);
  });
}
