// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/model_render_options.dart';
import 'package:anima_control/ui/model_stage.dart';

void main() {
  test('settingsSectionForKind is null for every ModelKind', () {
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
      ModelPlacement.parse({
        'x': double.nan,
        'y': double.infinity,
        'scale': double.negativeInfinity,
      }),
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

  test('parseVrmPlacement defaults and reads positioning models', () {
    expect(parseVrmPlacement(null), const ModelPlacement.identity());
    expect(
      parseVrmPlacement(null, modelKey: 'k'),
      const ModelPlacement.identity(),
    );
    expect(parseVrmPlacement({'models': {}}), const ModelPlacement.identity());
    expect(
      parseVrmPlacement({
        'models': {'k': 'nope'},
      }),
      const ModelPlacement.identity(),
    );
    expect(
      parseVrmPlacement({
        'models': {
          'k': {'x': 1.5, 'y': -2.5, 'scale': 0.5},
        },
      }, modelKey: 'k'),
      const ModelPlacement(x: 1.5, y: -2.5, scale: 0.5),
    );
    // Other keys are ignored.
    expect(
      parseVrmPlacement({
        'models': {
          'other': {'x': 9},
        },
      }, modelKey: 'k'),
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
