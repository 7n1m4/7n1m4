// SPDX-License-Identifier: MIT

// Unit + widget coverage for the daemon-backed model render options
// (`settings/spine`, `settings/mmd`, `settings/live2d`,
// `settings/positioning`): clamping/defaults in the pure parsers, the
// method-channel wire shape for `load`/`setOptions`, and NativeModelSurface
// forwarding, placement Transform, live `settings.changed` updates, and
// Cubism Core guidance. No GPU, no daemon, no platform channel beyond mocks.

import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';
import 'package:material_ui/material_ui.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_render_options.dart';
import 'package:anima_control/features/stage/native_model_surface.dart';
import 'package:anima_control/ui/model_stage.dart';

import 'support/fakes.dart';

const _asset = ResolvedModelAsset(
  path: '/models/test.spine',
  source: 'file',
  originalValue: '/models/test.spine',
  fingerprint: 'synthetic',
  byteLength: 3,
);

class _InMemoryResolver extends ModelAssetResolver {
  _InMemoryResolver(this.file) : super(cacheDirectory: Directory.systemTemp);
  final File file;
  @override
  Future<ResolvedModelAsset> resolve(DisplayModel model) async =>
      ResolvedModelAsset(
        path: file.absolute.path,
        source: 'file',
        originalValue: file.path,
        fingerprint: 'synthetic',
        byteLength: 3,
      );
}

/// Client double serving per-section settings maps, optionally throwing.
class _SettingsClient extends FakeChatClient {
  _SettingsClient(this.sections, {this.throwOnGet = false});

  final Map<String, Map<String, dynamic>> sections;
  final bool throwOnGet;
  final List<String> requestedSections = <String>[];

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    requestedSections.add(section);
    if (throwOnGet) throw StateError('settings unavailable');
    return sections[section] ?? const <String, dynamic>{};
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('parseSpineOptions', () {
    test('defaults when sections are absent', () {
      final config = parseSpineOptions(null, null);
      expect(config.nativeOptions, <String, dynamic>{
        'maxFps': 0,
        'renderScale': 1.0,
        'mixDuration': 0.2,
        'animationSpeed': 1.0,
        'idleAnimationEnabled': true,
      });
      expect(config.maxFps, 0);
      expect(config.placement, const ModelPlacement.identity());
    });

    test('clamps maxFps to 0..120 and maps it to maxFps', () {
      expect(parseSpineOptions({'maxFps': -5}, null).maxFps, 0);
      expect(parseSpineOptions({'maxFps': 999}, null).maxFps, 120);
      final config = parseSpineOptions({'maxFps': 60}, null);
      expect(config.maxFps, 60);
      expect(config.nativeOptions['maxFps'], 60);
    });

    test('clamps renderScale to 0.1..4.0', () {
      expect(
        parseSpineOptions({'renderScale': 0.01}, null).nativeOptions['renderScale'],
        0.1,
      );
      expect(
        parseSpineOptions({'renderScale': 99}, null).nativeOptions['renderScale'],
        4.0,
      );
      expect(
        parseSpineOptions({'renderScale': 2.5}, null).nativeOptions['renderScale'],
        2.5,
      );
    });

    test('clamps mixDuration to 0..60', () {
      expect(
        parseSpineOptions({'mixDuration': -1}, null).nativeOptions['mixDuration'],
        0.0,
      );
      expect(
        parseSpineOptions({'mixDuration': 999}, null).nativeOptions['mixDuration'],
        60.0,
      );
    });

    test('clamps animationSpeed to 0..16', () {
      expect(
        parseSpineOptions({'animationSpeed': -2}, null).nativeOptions['animationSpeed'],
        0.0,
      );
      expect(
        parseSpineOptions({'animationSpeed': 100}, null).nativeOptions['animationSpeed'],
        16.0,
      );
    });

    test('clamps negative and huge maxFps ints at the boundaries', () {
      expect(parseSpineOptions({'maxFps': -1}, null).maxFps, 0);
      expect(parseSpineOptions({'maxFps': 0}, null).maxFps, 0);
      expect(parseSpineOptions({'maxFps': 120}, null).maxFps, 120);
      expect(parseSpineOptions({'maxFps': 121}, null).maxFps, 120);
    });

    test('honours idleAnimationEnabled and falls back on wrong types', () {
      expect(
        parseSpineOptions(
          {'idleAnimationEnabled': false},
          null,
        ).nativeOptions['idleAnimationEnabled'],
        isFalse,
      );
      expect(
        parseSpineOptions(
          {'idleAnimationEnabled': 'yes'},
          null,
        ).nativeOptions['idleAnimationEnabled'],
        isTrue,
      );
      expect(
        parseSpineOptions(
          {'maxFps': 'fast', 'renderScale': double.nan},
          null,
        ).nativeOptions['maxFps'],
        0,
      );
      expect(
        parseSpineOptions(
          {'renderScale': double.nan},
          null,
        ).nativeOptions['renderScale'],
        1.0,
      );
    });

    test('R3: positioning.models[key] overrides spine.scalePos', () {
      final config = parseSpineOptions(
        {
          'scalePos': {'x': 1, 'y': 2, 'scale': 3},
        },
        {
          'models': {
            'hero': {'x': 10, 'y': 20, 'scale': 2},
          },
        },
        modelKey: 'hero',
      );
      expect(config.placement, const ModelPlacement(x: 10, y: 20, scale: 2));
    });

    test('R3: falls back to spine.scalePos when positioning has no entry', () {
      final config = parseSpineOptions(
        {
          'scalePos': {'x': 1, 'y': 2, 'scale': 3},
        },
        {
          'models': {'other': {'x': 9, 'y': 9, 'scale': 9}},
        },
        modelKey: 'hero',
      );
      expect(config.placement, const ModelPlacement(x: 1, y: 2, scale: 3));
    });

    test('R3: falls back to identity when neither placement exists', () {
      expect(
        parseSpineOptions({}, {}, modelKey: 'hero').placement,
        const ModelPlacement.identity(),
      );
      expect(
        parseSpineOptions(null, null, modelKey: 'hero').placement,
        const ModelPlacement.identity(),
      );
    });
  });

  group('parseMmdOptions', () {
    test('defaults when sections are absent', () {
      final config = parseMmdOptions(null, null);
      expect(config.nativeOptions, <String, dynamic>{
        'mmdIdleAnimationEnabled': true,
        'mmdRenderScale': 1.0,
      });
      expect(config.maxFps, 0);
      expect(config.placement, const ModelPlacement.identity());
    });

    test('clamps mmdRenderScale to 0.1..4.0', () {
      expect(
        parseMmdOptions({'mmdRenderScale': 0}, null).nativeOptions['mmdRenderScale'],
        0.1,
      );
      expect(
        parseMmdOptions({'mmdRenderScale': 42}, null).nativeOptions['mmdRenderScale'],
        4.0,
      );
      expect(
        parseMmdOptions(
          {'mmdRenderScale': 1.5},
          null,
        ).nativeOptions['mmdRenderScale'],
        1.5,
      );
    });

    test('honours mmdIdleAnimationEnabled', () {
      expect(
        parseMmdOptions(
          {'mmdIdleAnimationEnabled': false},
          null,
        ).nativeOptions['mmdIdleAnimationEnabled'],
        isFalse,
      );
      expect(
        parseMmdOptions(
          {'mmdIdleAnimationEnabled': 1},
          null,
        ).nativeOptions['mmdIdleAnimationEnabled'],
        isTrue,
      );
    });

    test('reads positioning.models[key] placement', () {
      final config = parseMmdOptions(
        null,
        {
          'models': {
            'hero': {'x': -4, 'y': 7, 'scale': 1.5},
          },
        },
        modelKey: 'hero',
      );
      expect(config.placement, const ModelPlacement(x: -4, y: 7, scale: 1.5));
    });
  });

  group('parseLive2dOptions', () {
    test('defaults all seven fields when absent', () {
      final config = parseLive2dOptions(null, null);
      expect(config.nativeOptions, <String, dynamic>{
        'live2dDisableFocus': false,
        'live2dFollowSpeed': 0.5,
        'live2dIdleAnimationEnabled': true,
        'live2dAutoBlinkEnabled': true,
        'live2dForceAutoBlinkEnabled': false,
        'live2dShadowEnabled': true,
        'live2dMaxFps': 0,
      });
      expect(config.maxFps, 0);
      expect(config.placement, const ModelPlacement.identity());
    });

    test('treats string booleans as the defaults, not truthy', () {
      final config = parseLive2dOptions({
        'live2dDisableFocus': 'true',
        'live2dIdleAnimationEnabled': 'false',
        'live2dAutoBlinkEnabled': 'false',
        'live2dForceAutoBlinkEnabled': 'true',
        'live2dShadowEnabled': 'false',
      }, null);
      expect(config.nativeOptions['live2dDisableFocus'], isFalse);
      expect(config.nativeOptions['live2dIdleAnimationEnabled'], isTrue);
      expect(config.nativeOptions['live2dAutoBlinkEnabled'], isTrue);
      expect(config.nativeOptions['live2dForceAutoBlinkEnabled'], isFalse);
      expect(config.nativeOptions['live2dShadowEnabled'], isTrue);
    });

    test('maps live2dMaxFps to maxFps and clamps it to 0..120', () {
      final config = parseLive2dOptions({'live2dMaxFps': 30}, null);
      expect(config.maxFps, 30);
      expect(config.nativeOptions['live2dMaxFps'], 30);
      expect(parseLive2dOptions({'live2dMaxFps': -1}, null).maxFps, 0);
      expect(parseLive2dOptions({'live2dMaxFps': 999}, null).maxFps, 120);
    });

    test('clamps live2dFollowSpeed to 0..1', () {
      expect(
        parseLive2dOptions(
          {'live2dFollowSpeed': -0.5},
          null,
        ).nativeOptions['live2dFollowSpeed'],
        0.0,
      );
      expect(
        parseLive2dOptions(
          {'live2dFollowSpeed': 2},
          null,
        ).nativeOptions['live2dFollowSpeed'],
        1.0,
      );
    });

    test('honours the boolean toggles', () {
      final config = parseLive2dOptions({
        'live2dDisableFocus': true,
        'live2dIdleAnimationEnabled': false,
        'live2dAutoBlinkEnabled': false,
        'live2dForceAutoBlinkEnabled': true,
        'live2dShadowEnabled': false,
      }, null);
      expect(config.nativeOptions['live2dDisableFocus'], isTrue);
      expect(config.nativeOptions['live2dIdleAnimationEnabled'], isFalse);
      expect(config.nativeOptions['live2dAutoBlinkEnabled'], isFalse);
      expect(config.nativeOptions['live2dForceAutoBlinkEnabled'], isTrue);
      expect(config.nativeOptions['live2dShadowEnabled'], isFalse);
    });

    test('reads positioning.models[key] placement', () {
      final config = parseLive2dOptions(
        null,
        {
          'models': {
            'hero': {'x': 3, 'y': -2, 'scale': 0.5},
          },
        },
        modelKey: 'hero',
      );
      expect(config.placement, const ModelPlacement(x: 3, y: -2, scale: 0.5));
    });
  });

  group('parseVrmPlacement', () {
    test('reads positioning.models[key]', () {
      expect(
        parseVrmPlacement(
          {
            'models': {
              'hero': {'x': 5, 'y': 6, 'scale': 2},
            },
          },
          modelKey: 'hero',
        ),
        const ModelPlacement(x: 5, y: 6, scale: 2),
      );
    });

    test('falls back to identity without a matching entry', () {
      expect(parseVrmPlacement(null), const ModelPlacement.identity());
      expect(parseVrmPlacement({}, modelKey: 'hero'), const ModelPlacement.identity());
      expect(
        parseVrmPlacement(
          {
            'models': {'other': {'x': 1, 'y': 1, 'scale': 1}},
          },
          modelKey: 'hero',
        ),
        const ModelPlacement.identity(),
      );
    });
  });

  group('settingsSectionForKind', () {
    test('maps spine/mmd/live2d and returns null for vrm/none/tachie', () {
      expect(settingsSectionForKind(ModelKind.spine), 'spine');
      expect(settingsSectionForKind(ModelKind.mmd), 'mmd');
      expect(settingsSectionForKind(ModelKind.live2d), 'live2d');
      expect(settingsSectionForKind(ModelKind.vrm), isNull);
      expect(settingsSectionForKind(ModelKind.none), isNull);
      expect(settingsSectionForKind(ModelKind.tachie), isNull);
    });

    test('covers every ModelKind value exactly once', () {
      // Exhaustive: every enum member maps either to its section or null.
      final mapped = <ModelKind, String?>{
        for (final kind in ModelKind.values) kind: settingsSectionForKind(kind),
      };
      expect(
        mapped,
        <ModelKind, String?>{
          ModelKind.none: null,
          ModelKind.vrm: null,
          ModelKind.spine: 'spine',
          ModelKind.mmd: 'mmd',
          ModelKind.live2d: 'live2d',
          ModelKind.tachie: null,
        },
      );
      expect(ModelKind.values, hasLength(6));
    });
  });

  group('ModelPlacement.parse edge cases', () {
    test('non-map inputs fall back to identity', () {
      for (final raw in <Object?>[null, 42, 'place', <int>[1, 2], true]) {
        expect(ModelPlacement.parse(raw), const ModelPlacement.identity());
        expect(ModelPlacement.parse(raw).isIdentity, isTrue);
      }
    });

    test('NaN and infinities fall back per axis', () {
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': double.nan,
          'y': double.infinity,
          'scale': double.negativeInfinity,
        }),
        const ModelPlacement.identity(),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': double.nan,
          'y': 5,
          'scale': 2,
        }),
        const ModelPlacement(x: 0, y: 5, scale: 2),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': 10,
          'y': double.infinity,
          'scale': double.nan,
        }),
        const ModelPlacement(x: 10, y: 0, scale: 1.0),
      );
    });

    test('string, bool and list axis values fall back per axis', () {
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': '42',
          'y': true,
          'scale': '2',
        }),
        const ModelPlacement.identity(),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': '42',
          'y': 3,
          'scale': <int>[2],
        }),
        const ModelPlacement(x: 0, y: 3, scale: 1.0),
      );
    });

    test('int axes convert to double and missing axes fall back', () {
      final placement = ModelPlacement.parse(<String, dynamic>{
        'x': 5,
        'scale': 2,
      });
      expect(placement, const ModelPlacement(x: 5, y: 0, scale: 2));
      expect(placement.x, 5.0);
      expect(placement.scale, 2.0);
    });

    test('clamps x/y to +-100000 and scale to 0.1..8.0', () {
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': -100001,
          'y': 100001,
          'scale': 0,
        }),
        const ModelPlacement(x: -100000, y: 100000, scale: 0.1),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': 100000,
          'y': -100000,
          'scale': 8.0,
        }),
        const ModelPlacement(x: 100000, y: -100000, scale: 8.0),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{'scale': 9}).scale,
        8.0,
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{'scale': 0.1}).scale,
        0.1,
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{'scale': 0.05}).scale,
        0.1,
      );
    });

    test('equality, hashCode, toString and isIdentity', () {
      const identity = ModelPlacement.identity();
      expect(identity.isIdentity, isTrue);
      expect(const ModelPlacement(x: 0, y: 0, scale: 1.0), identity);
      expect(
        const ModelPlacement(x: 0, y: 0, scale: 1.0).hashCode,
        identity.hashCode,
      );
      expect(ModelPlacement.parse(<String, dynamic>{}), identity);
      expect(const ModelPlacement(x: 1, y: 0, scale: 1.0).isIdentity, isFalse);
      expect(const ModelPlacement(x: 0, y: 0, scale: 2).isIdentity, isFalse);
      expect(
        const ModelPlacement(x: 1, y: 2, scale: 3) ==
            const ModelPlacement(x: 1, y: 2, scale: 3),
        isTrue,
      );
      expect(
        const ModelPlacement(x: 1, y: 2, scale: 3) ==
            const ModelPlacement(x: 1, y: 2, scale: 4),
        isFalse,
      );
      expect(
        const ModelPlacement(x: 1, y: 2, scale: 3).toString(),
        'ModelPlacement(x: 1.0, y: 2.0, scale: 3.0)',
      );
      expect(
        identity.toString(),
        'ModelPlacement(x: 0.0, y: 0.0, scale: 1.0)',
      );
    });
  });

  group('parsers reject non-finite, string and malformed sections', () {
    test('parseSpineOptions falls back on non-finite doubles', () {
      final config = parseSpineOptions(<String, dynamic>{
        'maxFps': double.infinity,
        'renderScale': double.negativeInfinity,
        'mixDuration': double.nan,
        'animationSpeed': double.infinity,
      }, null);
      expect(config.maxFps, 0);
      expect(config.nativeOptions['renderScale'], 1.0);
      expect(config.nativeOptions['mixDuration'], 0.2);
      expect(config.nativeOptions['animationSpeed'], 1.0);
      expect(
        parseSpineOptions(<String, dynamic>{'maxFps': double.nan}, null).maxFps,
        0,
      );
    });

    test('parseSpineOptions falls back on string numbers and booleans', () {
      final config = parseSpineOptions(<String, dynamic>{
        'maxFps': '60',
        'renderScale': '2',
        'idleAnimationEnabled': 'false',
      }, null);
      expect(config.maxFps, 0);
      expect(config.nativeOptions['renderScale'], 1.0);
      expect(config.nativeOptions['idleAnimationEnabled'], isTrue);
      expect(
        parseSpineOptions(<String, dynamic>{
          'idleAnimationEnabled': 0,
        }, null).nativeOptions['idleAnimationEnabled'],
        isTrue,
      );
      expect(
        parseSpineOptions(<String, dynamic>{
          'idleAnimationEnabled': false,
        }, null).nativeOptions['idleAnimationEnabled'],
        isFalse,
      );
    });

    test('parseSpineOptions: malformed positioning.models falls back to scalePos', () {
      final spine = <String, dynamic>{
        'scalePos': <String, dynamic>{'x': 1, 'y': 2, 'scale': 3},
      };
      for (final models in <Object?>[
        <dynamic>[<String, dynamic>{'x': 9}],
        null,
        42,
        'hero',
      ]) {
        expect(
          parseSpineOptions(
            spine,
            <String, dynamic>{'models': models},
            modelKey: 'hero',
          ).placement,
          const ModelPlacement(x: 1, y: 2, scale: 3),
        );
      }
    });

    test('parseSpineOptions: non-Map models[key] falls back to scalePos', () {
      final spine = <String, dynamic>{
        'scalePos': <String, dynamic>{'x': 1, 'y': 2, 'scale': 3},
      };
      for (final entry in <Object?>[42, 'hero', <int>[1, 2], null]) {
        expect(
          parseSpineOptions(
            spine,
            <String, dynamic>{
              'models': <String, dynamic>{'hero': entry},
            },
            modelKey: 'hero',
          ).placement,
          const ModelPlacement(x: 1, y: 2, scale: 3),
        );
      }
    });

    test('parseSpineOptions: malformed scalePos axes fall back per axis', () {
      expect(parseSpineOptions(<String, dynamic>{'scalePos': 42}, null).placement,
          const ModelPlacement.identity());
      expect(
        parseSpineOptions(<String, dynamic>{
          'scalePos': <String, dynamic>{
            'x': '9',
            'y': double.nan,
            'scale': 999,
          },
        }, null).placement,
        const ModelPlacement(x: 0, y: 0, scale: 8.0),
      );
      // A present positioning entry wins over scalePos even when one axis
      // is non-finite; that axis falls back to identity, not to scalePos.
      expect(
        parseSpineOptions(
          <String, dynamic>{
            'scalePos': <String, dynamic>{'x': 9, 'y': 9, 'scale': 9},
          },
          <String, dynamic>{
            'models': <String, dynamic>{
              'hero': <String, dynamic>{
                'x': double.nan,
                'y': 2,
                'scale': 3,
              },
            },
          },
          modelKey: 'hero',
        ).placement,
        const ModelPlacement(x: 0, y: 2, scale: 3),
      );
    });

    test('parseMmdOptions falls back on non-finite and string values', () {
      final config = parseMmdOptions(<String, dynamic>{
        'mmdRenderScale': double.infinity,
        'mmdIdleAnimationEnabled': 'false',
      }, null);
      expect(config.nativeOptions['mmdRenderScale'], 1.0);
      expect(config.nativeOptions['mmdIdleAnimationEnabled'], isTrue);
      expect(
        parseMmdOptions(<String, dynamic>{'mmdRenderScale': double.nan}, null)
            .nativeOptions['mmdRenderScale'],
        1.0,
      );
      expect(
        parseMmdOptions(<String, dynamic>{'mmdRenderScale': '2'}, null)
            .nativeOptions['mmdRenderScale'],
        1.0,
      );
      expect(
        parseMmdOptions(<String, dynamic>{'mmdRenderScale': -1}, null)
            .nativeOptions['mmdRenderScale'],
        0.1,
      );
    });

    test('parseMmdOptions: malformed positioning yields identity placement', () {
      for (final positioning in <Map<String, dynamic>?>[
        <String, dynamic>{
          'models': <dynamic>[1, 2],
        },
        <String, dynamic>{'models': null},
        <String, dynamic>{'models': 42},
        <String, dynamic>{
          'models': <String, dynamic>{'hero': 42},
        },
        <String, dynamic>{
          'models': <String, dynamic>{'hero': 'here'},
        },
        <String, dynamic>{
          'models': <String, dynamic>{
            'hero': <String, dynamic>{
              'x': double.infinity,
              'y': '7',
              'scale': double.nan,
            },
          },
        },
      ]) {
        expect(
          parseMmdOptions(null, positioning, modelKey: 'hero').placement,
          const ModelPlacement.identity(),
        );
      }
    });

    test('parseLive2dOptions falls back on non-finite and string values', () {
      final config = parseLive2dOptions(<String, dynamic>{
        'live2dFollowSpeed': double.infinity,
        'live2dMaxFps': double.infinity,
        'live2dDisableFocus': 'true',
        'live2dIdleAnimationEnabled': 'false',
        'live2dShadowEnabled': 1,
      }, null);
      expect(config.nativeOptions['live2dFollowSpeed'], 0.5);
      expect(config.maxFps, 0);
      expect(config.nativeOptions['live2dDisableFocus'], isFalse);
      expect(config.nativeOptions['live2dIdleAnimationEnabled'], isTrue);
      expect(config.nativeOptions['live2dShadowEnabled'], isTrue);
      expect(
        parseLive2dOptions(<String, dynamic>{
          'live2dFollowSpeed': double.nan,
        }, null).nativeOptions['live2dFollowSpeed'],
        0.5,
      );
      expect(
        parseLive2dOptions(<String, dynamic>{
          'live2dFollowSpeed': '0.9',
          'live2dMaxFps': '30',
        }, null).nativeOptions['live2dFollowSpeed'],
        0.5,
      );
      expect(
        parseLive2dOptions(<String, dynamic>{
          'live2dFollowSpeed': '0.9',
          'live2dMaxFps': '30',
        }, null).maxFps,
        0,
      );
    });

    test('parseLive2dOptions: malformed positioning yields identity placement', () {
      for (final positioning in <Map<String, dynamic>?>[
        <String, dynamic>{
          'models': <dynamic>[1],
        },
        <String, dynamic>{'models': null},
        <String, dynamic>{'models': 7},
        <String, dynamic>{
          'models': <String, dynamic>{'hero': <int>[1, 2, 3]},
        },
        <String, dynamic>{
          'models': <String, dynamic>{'hero': null},
        },
      ]) {
        expect(
          parseLive2dOptions(null, positioning, modelKey: 'hero').placement,
          const ModelPlacement.identity(),
        );
      }
    });

    test('parseVrmPlacement: malformed positioning yields identity', () {
      for (final positioning in <Map<String, dynamic>?>[
        <String, dynamic>{
          'models': <dynamic>[1],
        },
        <String, dynamic>{'models': null},
        <String, dynamic>{'models': 42},
        <String, dynamic>{
          'models': <String, dynamic>{'hero': 42},
        },
        <String, dynamic>{
          'models': <String, dynamic>{'hero': 'hero'},
        },
        <String, dynamic>{
          'models': <String, dynamic>{
            'hero': <String, dynamic>{
              'x': '5',
              'y': double.negativeInfinity,
              'scale': double.nan,
            },
          },
        },
      ]) {
        expect(
          parseVrmPlacement(positioning, modelKey: 'hero'),
          const ModelPlacement.identity(),
        );
      }
      // No modelKey: even a well-formed entry is not selected.
      expect(
        parseVrmPlacement(<String, dynamic>{
          'models': <String, dynamic>{
            'hero': <String, dynamic>{'x': 5, 'y': 6, 'scale': 2},
          },
        }),
        const ModelPlacement.identity(),
      );
    });
  });

  group('MethodChannelModelBackend options wire shape', () {
    const channelName = '${kAnimaRenderChannelPrefix}spine-options';
    const channel = MethodChannel(channelName);
    final messenger = TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
    final calls = <MethodCall>[];

    setUp(() {
      calls.clear();
      messenger.setMockMethodCallHandler(channel, (call) async {
        calls.add(call);
        if (call.method == 'load') {
          return <String, dynamic>{'handle': 'h-1', 'textureId': 7};
        }
        return null;
      });
    });

    tearDown(() {
      messenger.setMockMethodCallHandler(channel, null);
      channel.setMethodCallHandler(null);
    });

    test('load with options sends optionsJson and maxFps', () async {
      final backend = MethodChannelModelBackend(
        ModelKind.spine,
        channelName,
        channel: channel,
      );
      final options = <String, dynamic>{'maxFps': 60, 'renderScale': 2.0};
      await backend.load(_asset, options: options);

      expect(calls, hasLength(1));
      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args['path'], _asset.path);
      expect(args['source'], _asset.source);
      expect(jsonDecode(args['optionsJson'] as String), options);
      expect(args['maxFps'], 60);
    });

    test('load with live2dMaxFps maps it to the maxFps argument', () async {
      final backend = MethodChannelModelBackend(
        ModelKind.live2d,
        channelName,
        channel: channel,
      );
      await backend.load(_asset, options: {'live2dMaxFps': 30});

      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args['maxFps'], 30);
      expect(
        jsonDecode(args['optionsJson'] as String),
        <String, dynamic>{'live2dMaxFps': 30},
      );
    });

    test('load without options sends only path and source', () async {
      final backend = MethodChannelModelBackend(
        ModelKind.spine,
        channelName,
        channel: channel,
      );
      await backend.load(_asset);

      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args.keys.toSet(), <String>{'path', 'source'});
    });

    test('setOptions sends handle, optionsJson and maxFps', () async {
      final backend = MethodChannelModelBackend(
        ModelKind.spine,
        channelName,
        channel: channel,
      );
      await backend.setOptions(
        const NativeModelHandle('h-1', textureId: 7),
        <String, dynamic>{'maxFps': 24, 'renderScale': 1.5},
      );

      expect(calls.single.method, 'setOptions');
      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args['handle'], 'h-1');
      expect(
        jsonDecode(args['optionsJson'] as String),
        <String, dynamic>{'maxFps': 24, 'renderScale': 1.5},
      );
      expect(args['maxFps'], 24);
    });
  });

  group('NativeModelSurface render options', () {
    late Directory temp;
    late File file;
    late RecordingModelBackend backend;

    setUp(() async {
      temp = await Directory.systemTemp.createTemp('render-options-test-');
      file = File('${temp.path}${Platform.pathSeparator}model.spine')
        ..writeAsBytesSync(<int>[1, 2, 3]);
      backend = RecordingModelBackend(ModelKind.spine);
    });

    tearDown(() async {
      if (await temp.exists()) await temp.delete(recursive: true);
    });

    DisplayModel spineModel() => DisplayModel(
      kind: ModelKind.spine,
      asset: ModelAssetRef(
        kind: ModelKind.spine,
        source: 'file',
        value: file.path,
      ),
      displayModelId: 'hero',
    );

    Future<void> pumpSurface(
      WidgetTester tester,
      DaemonClient client, {
      DisplayModel? model,
    }) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: NativeModelSurface(
              client: client,
              model: model ?? spineModel(),
              backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
                ModelKind.spine: backend,
                ModelKind.live2d: backend,
              }),
              resolver: _InMemoryResolver(file),
            ),
          ),
        ),
      );
      await tester.pump();
      for (var i = 0; i < 3; i++) {
        await tester.runAsync(() async {
          await Future<void>.delayed(const Duration(milliseconds: 10));
        });
        await tester.pump();
      }
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 10));
      }
    }

    testWidgets(
      'reads spine+positioning before load, forwards options, wraps Texture in Transform',
      (tester) async {
        final client = _SettingsClient(<String, Map<String, dynamic>>{
          'spine': <String, dynamic>{
            'maxFps': 60,
            'renderScale': 2.0,
            'mixDuration': 0.4,
            'animationSpeed': 1.25,
            'idleAnimationEnabled': false,
          },
          'positioning': <String, dynamic>{
            'models': <String, dynamic>{
              'hero': <String, dynamic>{'x': 12, 'y': -8, 'scale': 1.5},
            },
          },
        });
        addTearDown(client.dispose);

        await pumpSurface(tester, client);

        expect(client.requestedSections, containsAll(<String>['spine', 'positioning']));
        expect(backend.loaded, hasLength(1));
        expect(backend.lastLoadOptions, <String, dynamic>{
          'maxFps': 60,
          'renderScale': 2.0,
          'mixDuration': 0.4,
          'animationSpeed': 1.25,
          'idleAnimationEnabled': false,
        });
        expect(find.byType(Texture), findsOneWidget);
        final transform = find.ancestor(
          of: find.byType(Texture),
          matching: find.byType(Transform),
        );
        expect(transform, findsWidgets);
        final translate = tester.widgetList<Transform>(find.byType(Transform));
        expect(
          translate.any((t) => t.transform.getTranslation().x == 12),
          isTrue,
        );
      },
    );

    testWidgets(
      'settings.changed for spine/positioning updates placement and forwards setOptions',
      (tester) async {
        final client = _SettingsClient(<String, Map<String, dynamic>>{
          'spine': <String, dynamic>{'maxFps': 30},
          'positioning': <String, dynamic>{
            'models': <String, dynamic>{
              'hero': <String, dynamic>{'x': 1, 'y': 1, 'scale': 1},
            },
          },
        });
        addTearDown(client.dispose);
        await pumpSurface(tester, client);
        expect(backend.optionsUpdates, isEmpty);

        // Live edit: new spine knobs + new placement, then the daemon event.
        client.sections['spine'] = <String, dynamic>{
          'maxFps': 90,
          'renderScale': 3.0,
        };
        client.sections['positioning'] = <String, dynamic>{
          'models': <String, dynamic>{
            'hero': <String, dynamic>{'x': 40, 'y': -20, 'scale': 2.0},
          },
        };
        client.emitEvent(
          const GatewayEventFrame(
            topic: EventTopic.settingsChanged,
            rawTopic: 'settings.changed',
            data: <String, dynamic>{'section': 'spine'},
          ),
        );
        await tester.pump();
        for (var i = 0; i < 3; i++) {
          await tester.runAsync(() async {
            await Future<void>.delayed(const Duration(milliseconds: 10));
          });
          await tester.pump();
        }

        expect(backend.optionsUpdates, hasLength(1));
        expect(backend.optionsUpdates.single['maxFps'], 90);
        expect(backend.optionsUpdates.single['renderScale'], 3.0);
        final translates = tester
            .widgetList<Transform>(find.byType(Transform))
            .toList();
        expect(
          translates.any((t) => t.transform.getTranslation().x == 40),
          isTrue,
        );

        // A positioning-only change also refreshes placement + options.
        client.sections['positioning'] = <String, dynamic>{
          'models': <String, dynamic>{
            'hero': <String, dynamic>{'x': 0, 'y': 0, 'scale': 1},
          },
        };
        client.emitEvent(
          const GatewayEventFrame(
            topic: EventTopic.settingsChanged,
            rawTopic: 'settings.changed',
            data: <String, dynamic>{'section': 'positioning'},
          ),
        );
        await tester.pump();
        for (var i = 0; i < 3; i++) {
          await tester.runAsync(() async {
            await Future<void>.delayed(const Duration(milliseconds: 10));
          });
          await tester.pump();
        }
        expect(backend.optionsUpdates, hasLength(2));
      },
    );

    testWidgets(
      'Cubism Core load failure renders AIRI_CUBISM_NATIVE_DIR guidance',
      (tester) async {
        backend.onLoad = (asset) async => throw const ModelBackendException(
          'runtime-unavailable',
          'Cubism Core not present at the configured path.',
        );
        final client = _SettingsClient(<String, Map<String, dynamic>>{});
        addTearDown(client.dispose);

        await pumpSurface(
          tester,
          client,
          model: DisplayModel(
            kind: ModelKind.live2d,
            asset: ModelAssetRef(
              kind: ModelKind.live2d,
              source: 'file',
              value: file.path,
            ),
            displayModelId: 'hero',
          ),
        );

        expect(find.byIcon(Icons.error_outline), findsOneWidget);
        expect(find.textContaining('Cubism Core not present'), findsOneWidget);
        expect(
          find.textContaining('AIRI_CUBISM_NATIVE_DIR'),
          findsOneWidget,
        );
      },
    );

    testWidgets('fail-soft when settingsGet throws: still loads with defaults', (
      tester,
    ) async {
      final client = _SettingsClient(
        const <String, Map<String, dynamic>>{},
        throwOnGet: true,
      );
      addTearDown(client.dispose);

      await pumpSurface(tester, client);

      expect(backend.loaded, hasLength(1));
      expect(backend.lastLoadOptions, <String, dynamic>{
        'maxFps': 0,
        'renderScale': 1.0,
        'mixDuration': 0.2,
        'animationSpeed': 1.0,
        'idleAnimationEnabled': true,
      });
      expect(find.byType(Texture), findsOneWidget);
      expect(find.byIcon(Icons.error_outline), findsNothing);
    });
  });
}
