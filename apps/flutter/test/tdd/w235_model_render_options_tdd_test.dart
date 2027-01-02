// SPDX-License-Identifier: MIT
// W235: missed-branch coverage for model_render_options pure parsers.

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_render_options.dart';
import 'package:anima_control/ui/model_stage.dart';

void main() {
  group('ModelPlacement parse/shape edges', () {
    test('empty map, null axes, and nested wrong types fall back per axis', () {
      expect(
        ModelPlacement.parse(<String, dynamic>{}),
        const ModelPlacement.identity(),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': null,
          'y': <String, dynamic>{'nested': 1},
          'scale': null,
        }),
        const ModelPlacement.identity(),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': -0.0,
          'y': 2,
          'scale': true,
        }),
        const ModelPlacement(x: 0, y: 2, scale: 1.0),
      );
    });

    test('exact clamp boundaries are preserved, just outside is clamped', () {
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': -100000.0,
          'y': 100000.0,
          'scale': 8.0,
        }).scale,
        8.0,
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': -100000.1,
          'y': 100000.1,
          'scale': 8.1,
        }),
        const ModelPlacement(x: -100000, y: 100000, scale: 8.0),
      );
      expect(ModelPlacement.parse(<String, dynamic>{'scale': 0.1}).scale, 0.1);
      expect(
        ModelPlacement.parse(<String, dynamic>{'scale': 0.099}).scale,
        0.1,
      );
    });

    test('equality distinguishes type/axis and toString names fields', () {
      const a = ModelPlacement(x: 1, y: 2, scale: 3);
      expect(a == Object(), isFalse);
      expect(a == const ModelPlacement(x: 1, y: 2, scale: 3), isTrue);
      expect(a == const ModelPlacement(x: 1, y: 9, scale: 3), isFalse);
      expect(a.toString(), 'ModelPlacement(x: 1.0, y: 2.0, scale: 3.0)');
      expect(const ModelPlacement.identity().isIdentity, isTrue);
      expect(const ModelPlacement(x: 0, y: 0, scale: 0.1).isIdentity, isFalse);
    });

    test('non-Map collections and scalars are identity, Map subclass-ish shapes parse', () {
      for (final raw in <Object?>[
        <int>[],
        <String>{'x'},
        0,
        1.5,
        false,
      ]) {
        expect(ModelPlacement.parse(raw), const ModelPlacement.identity());
      }
      expect(
        ModelPlacement.parse(<Object?, Object?>{'x': 4, 1: 'ignore'}),
        const ModelPlacement(x: 4, y: 0, scale: 1.0),
      );
    });
  });

  group('positioning raw lookup branches', () {
    Map<String, dynamic> withHero(Object? hero) => <String, dynamic>{
      'models': <String, dynamic>{'hero': hero},
    };

    test('models non-map, missing, or candidate non-map yields identity', () {
      expect(
        parseVrmPlacement(<String, dynamic>{'models': 'x'}, modelKey: 'hero'),
        const ModelPlacement.identity(),
      );
      expect(
        parseVrmPlacement(<String, dynamic>{'models': null}, modelKey: 'hero'),
        const ModelPlacement.identity(),
      );
      expect(
        parseVrmPlacement(withHero('place'), modelKey: 'hero'),
        const ModelPlacement.identity(),
      );
      expect(
        parseVrmPlacement(withHero(<int>[1, 2]), modelKey: 'hero'),
        const ModelPlacement.identity(),
      );
      expect(
        parseVrmPlacement(withHero(null), modelKey: 'hero'),
        const ModelPlacement.identity(),
      );
    });

    test('null modelKey ignores a present positioning entry', () {
      final pos = withHero(<String, dynamic>{'x': 9, 'y': 9, 'scale': 9});
      expect(parseVrmPlacement(pos), const ModelPlacement.identity());
    });

    test('empty-string modelKey only matches an empty-string entry', () {
      expect(
        parseVrmPlacement(withHero(<String, dynamic>{'x': 9}), modelKey: ''),
        const ModelPlacement.identity(),
      );
      final pos = <String, dynamic>{
        'models': <String, dynamic>{
          '': <String, dynamic>{'x': 7},
        },
      };
      expect(
        parseVrmPlacement(pos, modelKey: ''),
        const ModelPlacement(x: 7, y: 0, scale: 1.0),
      );
    });

    test('positioning entry present as an empty map still yields identity', () {
      final pos = withHero(<String, dynamic>{});
      expect(
        parseVrmPlacement(pos, modelKey: 'hero'),
        const ModelPlacement.identity(),
      );
    });
  });

  group('settingsSectionForKind and ModelRenderConfig', () {
    test('every kind has no render section', () {
      expect(ModelKind.values.length, 3);
      for (final kind in ModelKind.values) {
        expect(settingsSectionForKind(kind), isNull, reason: kind.name);
      }
    });

    test('ModelRenderConfig stores fields verbatim via const constructor', () {
      const placement = ModelPlacement(x: 1, y: 2, scale: 3);
      const options = <String, dynamic>{'k': 1};
      const config = ModelRenderConfig(
        nativeOptions: options,
        placement: placement,
        maxFps: 42,
      );
      expect(config.nativeOptions, same(options));
      expect(config.placement, placement);
      expect(config.maxFps, 42);
    });
  });
}
