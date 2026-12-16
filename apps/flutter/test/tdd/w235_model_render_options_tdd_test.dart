// SPDX-License-Identifier: MIT
// W235: missed-branch coverage for model_render_options pure parsers.

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_render_options.dart';
import 'package:anima_control/ui/model_stage.dart';

void main() {
  group('ModelPlacement parse/shape edges', () {
    test('empty map, null axes, and nested wrong types fall back per axis', () {
      expect(ModelPlacement.parse(<String, dynamic>{}),
          const ModelPlacement.identity());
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
      expect(ModelPlacement.parse(<String, dynamic>{'scale': 0.099}).scale, 0.1);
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
      expect(parseVrmPlacement(<String, dynamic>{'models': 'x'}, modelKey: 'hero'),
          const ModelPlacement.identity());
      expect(parseVrmPlacement(<String, dynamic>{'models': null}, modelKey: 'hero'),
          const ModelPlacement.identity());
      expect(parseVrmPlacement(withHero('place'), modelKey: 'hero'),
          const ModelPlacement.identity());
      expect(parseVrmPlacement(withHero(<int>[1, 2]), modelKey: 'hero'),
          const ModelPlacement.identity());
      expect(parseVrmPlacement(withHero(null), modelKey: 'hero'),
          const ModelPlacement.identity());
    });

    test('null modelKey ignores a present positioning entry', () {
      final pos = withHero(<String, dynamic>{'x': 9, 'y': 9, 'scale': 9});
      expect(parseVrmPlacement(pos), const ModelPlacement.identity());
      expect(parseMmdOptions(null, pos).placement,
          const ModelPlacement.identity());
      expect(parseLive2dOptions(null, pos).placement,
          const ModelPlacement.identity());
    });

    test('empty-string modelKey only matches an empty-string entry', () {
      expect(parseVrmPlacement(withHero(<String, dynamic>{'x': 9}), modelKey: ''),
          const ModelPlacement.identity());
      final pos = <String, dynamic>{
        'models': <String, dynamic>{
          '': <String, dynamic>{'x': 7},
        },
      };
      expect(parseVrmPlacement(pos, modelKey: ''),
          const ModelPlacement(x: 7, y: 0, scale: 1.0));
    });

    test('positioning entry present as empty map still wins for VRM/MMD/Live2D', () {
      final pos = withHero(<String, dynamic>{});
      expect(parseVrmPlacement(pos, modelKey: 'hero'),
          const ModelPlacement.identity());
    });
  });

  group('parseSpineOptions branches', () {
    test('empty-map positioning entry suppresses scalePos (non-null wins)', () {
      final config = parseSpineOptions(
        <String, dynamic>{
          'scalePos': <String, dynamic>{'x': 1, 'y': 2, 'scale': 3},
        },
        <String, dynamic>{
          'models': <String, dynamic>{'hero': <String, dynamic>{}},
        },
        modelKey: 'hero',
      );
      expect(config.placement, const ModelPlacement.identity());
    });

    test('non-map positioning candidate falls through to scalePos', () {
      final config = parseSpineOptions(
        <String, dynamic>{
          'scalePos': <String, dynamic>{'x': 1, 'y': 2, 'scale': 3},
        },
        <String, dynamic>{
          'models': <String, dynamic>{'hero': 'elsewhere'},
        },
        modelKey: 'hero',
      );
      expect(config.placement, const ModelPlacement(x: 1, y: 2, scale: 3));
    });

    test('models non-map and null modelKey both fall through to scalePos', () {
      final spine = <String, dynamic>{
        'scalePos': <String, dynamic>{'x': 4},
      };
      expect(
        parseSpineOptions(spine, <String, dynamic>{'models': 42}, modelKey: 'hero')
            .placement,
        const ModelPlacement(x: 4, y: 0, scale: 1.0),
      );
      expect(
        parseSpineOptions(
          spine,
          <String, dynamic>{
            'models': <String, dynamic>{
              'hero': <String, dynamic>{'x': 9},
            },
          },
        ).placement,
        const ModelPlacement(x: 4, y: 0, scale: 1.0),
      );
    });

    test('scalePos non-map or partial axes parse independently', () {
      for (final bad in <Object?>['here', 3, <int>[1], null]) {
        expect(
          parseSpineOptions(<String, dynamic>{'scalePos': bad}, null).placement,
          const ModelPlacement.identity(),
        );
      }
      expect(
        parseSpineOptions(
          <String, dynamic>{
            'scalePos': <String, dynamic>{'y': -6},
          },
          null,
        ).placement,
        const ModelPlacement(x: 0, y: -6, scale: 1.0),
      );
    });

    test('double maxFps truncates toward zero before clamping; infinite falls back', () {
      expect(parseSpineOptions(<String, dynamic>{'maxFps': 60.9}, null).maxFps, 60);
      expect(parseSpineOptions(<String, dynamic>{'maxFps': -0.9}, null).maxFps, 0);
      expect(parseSpineOptions(<String, dynamic>{'maxFps': 120.9}, null).maxFps, 120);
      expect(
        parseSpineOptions(<String, dynamic>{'maxFps': double.infinity}, null).maxFps,
        0,
      );
      expect(
        parseSpineOptions(
          <String, dynamic>{'maxFps': double.negativeInfinity},
          null,
        ).maxFps,
        0,
      );
      expect(parseSpineOptions(<String, dynamic>{'maxFps': true}, null).maxFps, 0);
      expect(parseSpineOptions(<String, dynamic>{'maxFps': null}, null).maxFps, 0);
    });

    test('non-finite/wrong-type doubles fall back per field, exact bounds kept', () {
      final config = parseSpineOptions(<String, dynamic>{
        'renderScale': double.infinity,
        'mixDuration': double.nan,
        'animationSpeed': <int>[1],
        'idleAnimationEnabled': null,
      }, null);
      expect(config.nativeOptions['renderScale'], 1.0);
      expect(config.nativeOptions['mixDuration'], 0.2);
      expect(config.nativeOptions['animationSpeed'], 1.0);
      expect(config.nativeOptions['idleAnimationEnabled'], isTrue);

      final bounds = parseSpineOptions(<String, dynamic>{
        'renderScale': 0.1,
        'mixDuration': 60.0,
        'animationSpeed': 16.0,
      }, null);
      expect(bounds.nativeOptions['renderScale'], 0.1);
      expect(bounds.nativeOptions['mixDuration'], 60.0);
      expect(bounds.nativeOptions['animationSpeed'], 16.0);
    });

    test('unknown spine keys do not leak into nativeOptions', () {
      final config = parseSpineOptions(<String, dynamic>{
        'unknown': 123,
        'renderScale': 2,
      }, null);
      expect(config.nativeOptions.keys,
          containsAll(<String>['maxFps', 'renderScale', 'mixDuration', 'animationSpeed', 'idleAnimationEnabled']));
      expect(config.nativeOptions.containsKey('unknown'), isFalse);
      expect(config.nativeOptions.length, 5);
    });
  });

  group('parseMmdOptions branches', () {
    test('non-finite/wrong booleans and bounds', () {
      final config = parseMmdOptions(<String, dynamic>{
        'mmdIdleAnimationEnabled': <String, dynamic>{},
        'mmdRenderScale': double.nan,
      }, null);
      expect(config.nativeOptions['mmdIdleAnimationEnabled'], isTrue);
      expect(config.nativeOptions['mmdRenderScale'], 1.0);
      expect(parseMmdOptions(<String, dynamic>{'mmdRenderScale': 0.1}, null).nativeOptions['mmdRenderScale'], 0.1);
      expect(parseMmdOptions(<String, dynamic>{'mmdRenderScale': 4.0}, null).nativeOptions['mmdRenderScale'], 4.0);
      expect(parseMmdOptions(<String, dynamic>{'mmdRenderScale': double.infinity}, null).nativeOptions['mmdRenderScale'], 1.0);
      expect(parseMmdOptions(<String, dynamic>{'mmdIdleAnimationEnabled': null}, null).nativeOptions['mmdIdleAnimationEnabled'], isTrue);
    });

    test('does not expose maxFps and ignores a maxFps input', () {
      final config = parseMmdOptions(<String, dynamic>{'maxFps': 60}, null);
      expect(config.maxFps, 0);
      expect(config.nativeOptions.containsKey('maxFps'), isFalse);
      expect(config.nativeOptions.keys,
          unorderedEquals(<String>['mmdIdleAnimationEnabled', 'mmdRenderScale']));
    });
  });

  group('parseLive2dOptions branches', () {
    test('live2dMaxFps truncates doubles, non-finite/wrong-type falls back', () {
      expect(parseLive2dOptions(<String, dynamic>{'live2dMaxFps': 29.9}, null).maxFps, 29);
      expect(parseLive2dOptions(<String, dynamic>{'live2dMaxFps': 120.0}, null).maxFps, 120);
      expect(parseLive2dOptions(<String, dynamic>{'live2dMaxFps': double.infinity}, null).maxFps, 0);
      expect(parseLive2dOptions(<String, dynamic>{'live2dMaxFps': '30'}, null).maxFps, 0);
      expect(
        parseLive2dOptions(<String, dynamic>{'live2dMaxFps': 45}, null).nativeOptions['live2dMaxFps'],
        45,
      );
    });

    test('followSpeed NaN/inf/wrong-type defaults and exact bounds kept', () {
      for (final bad in <Object?>[double.nan, double.infinity, 'fast', null, true]) {
        expect(
          parseLive2dOptions(<String, dynamic>{'live2dFollowSpeed': bad}, null).nativeOptions['live2dFollowSpeed'],
          0.5,
        );
      }
      expect(parseLive2dOptions(<String, dynamic>{'live2dFollowSpeed': 0.0}, null).nativeOptions['live2dFollowSpeed'], 0.0);
      expect(parseLive2dOptions(<String, dynamic>{'live2dFollowSpeed': 1.0}, null).nativeOptions['live2dFollowSpeed'], 1.0);
    });

    test('null/wrong-type booleans keep each distinct fallback', () {
      final config = parseLive2dOptions(<String, dynamic>{
        'live2dDisableFocus': null,
        'live2dIdleAnimationEnabled': 0,
        'live2dAutoBlinkEnabled': const <int>[],
        'live2dForceAutoBlinkEnabled': 'yes',
        'live2dShadowEnabled': null,
      }, null);
      expect(config.nativeOptions['live2dDisableFocus'], isFalse);
      expect(config.nativeOptions['live2dIdleAnimationEnabled'], isTrue);
      expect(config.nativeOptions['live2dAutoBlinkEnabled'], isTrue);
      expect(config.nativeOptions['live2dForceAutoBlinkEnabled'], isFalse);
      expect(config.nativeOptions['live2dShadowEnabled'], isTrue);
      expect(config.nativeOptions.length, 7);
    });
  });

  group('settingsSectionForKind and ModelRenderConfig', () {
    test('every kind maps once; unknown-to-section kinds are null', () {
      expect(ModelKind.values.length, 6);
      final sections = ModelKind.values.map(settingsSectionForKind).toList();
      expect(sections.where((s) => s != null).toSet(),
          <String>{'spine', 'mmd', 'live2d'});
      expect(settingsSectionForKind(ModelKind.vrm), isNull);
      expect(settingsSectionForKind(ModelKind.none), isNull);
      expect(settingsSectionForKind(ModelKind.tachie), isNull);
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
