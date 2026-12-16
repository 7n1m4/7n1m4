// SPDX-License-Identifier: MIT

// Deterministic unit tests for the stage's static model-runtime policy:
// platform availability, renderer capability gating, and the failure reasons
// exposed when a kind cannot render. Pure function tests only: no plugin, no
// GPU, no daemon, and no asset on disk.

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_runtime.dart';
import 'package:anima_control/ui/model_stage.dart';

/// The four kinds with a native runtime entry, in registry order.
const List<ModelKind> kNativeKinds = <ModelKind>[
  ModelKind.vrm,
  ModelKind.spine,
  ModelKind.mmd,
  ModelKind.live2d,
];

void main() {
  group('platform availability (supportedModelKinds defaults)', () {
    test('only linux registers a native renderer; every other platform is empty',
        () {
      for (final platform in TargetPlatform.values) {
        final kinds = supportedModelKinds(platform);
        if (platform == TargetPlatform.linux) {
          expect(
            kinds,
            kNativeKinds,
            reason: 'linux default surface',
          );
        } else {
          expect(
            kinds,
            isEmpty,
            reason: '${platform.name} registers no native renderer',
          );
        }
      }
    });
  });

  group('renderer capability gating (non-native kinds)', () {
    test('tachie and none never appear on the native renderer surface',
        () {
      for (final platform in TargetPlatform.values) {
        for (final registered in <Set<ModelKind>>[
          const <ModelKind>{},
          ModelKind.values.toSet(),
        ]) {
          final kinds = supportedModelKinds(platform, registeredKinds: registered);
          expect(
            kinds,
            isNot(contains(ModelKind.none)),
            reason: '${platform.name}/${registered.length} excludes none',
          );
          expect(
            kinds,
            isNot(contains(ModelKind.tachie)),
            reason: '${platform.name}/${registered.length} excludes tachie',
          );
        }
      }
    });
  });

  group('renderer capability gating (registeredKinds override)', () {
    test('the override wins on any platform, in registry order, and drops '
        'kinds with no runtime entry', () {
      expect(
        supportedModelKinds(
          TargetPlatform.android,
          registeredKinds: const <ModelKind>{ModelKind.mmd},
        ),
        <ModelKind>[ModelKind.mmd],
        reason: 'an explicit override decides even where the platform default '
            'is empty',
      );
      expect(
        supportedModelKinds(
          TargetPlatform.linux,
          registeredKinds: const <ModelKind>{
            ModelKind.live2d,
            ModelKind.vrm,
          },
        ),
        <ModelKind>[ModelKind.vrm, ModelKind.live2d],
        reason: 'output order follows the registry, not the override set',
      );
      expect(
        supportedModelKinds(
          TargetPlatform.linux,
          registeredKinds: ModelKind.values.toSet(),
        ),
        kNativeKinds,
        reason: 'none and tachie are listed but have no runtime entry',
      );
      expect(
        supportedModelKinds(
          TargetPlatform.linux,
          registeredKinds: const <ModelKind>{},
        ),
        isEmpty,
        reason: 'an empty override hides every available renderer',
      );
    });
  });

  group('registeredKinds override is a per-call input', () {
    test('an override never mutates the default or leaks between calls', () {
      expect(
        supportedModelKinds(TargetPlatform.linux),
        kNativeKinds,
        reason: 'baseline before any override',
      );

      supportedModelKinds(
        TargetPlatform.android,
        registeredKinds: ModelKind.values.toSet(),
      );
      expect(
        supportedModelKinds(TargetPlatform.android),
        isEmpty,
        reason: 'a permissive override must not change the platform default',
      );

      supportedModelKinds(
        TargetPlatform.linux,
        registeredKinds: const <ModelKind>{},
      );
      expect(
        supportedModelKinds(TargetPlatform.linux),
        kNativeKinds,
        reason: 'an empty override must not leak into later calls',
      );
    });
  });

  group('runtimeFor failure reasons', () {
    test('returns the identical registry entry when a runtime exists and '
        'throws StateError for display-model kinds with no runtime entry',
        () {
      for (final info in kModelRuntimes) {
        expect(runtimeFor(info.kind), same(info), reason: info.kind.name);
        expect(info.isAvailable, isTrue, reason: info.kind.name);
        expect(info.channelName, isNotEmpty, reason: info.kind.name);
      }
      for (final kind in <ModelKind>[ModelKind.none, ModelKind.tachie]) {
        expect(
          () => runtimeFor(kind),
          throwsStateError,
          reason: '${kind.name} has no runtime entry',
        );
      }
    });
  });

  group('the gate never advertises a blocked backend', () {
    test('every surfaced kind is available and linux shows no available '
        'runtime that it hides', () {
      final available = <ModelKind>{
        for (final info in kModelRuntimes)
          if (info.isAvailable) info.kind,
      };

      for (final platform in TargetPlatform.values) {
        for (final registered in <Set<ModelKind>>[
          const <ModelKind>{},
          const <ModelKind>{ModelKind.vrm},
          ModelKind.values.toSet(),
        ]) {
          for (final kind in supportedModelKinds(
            platform,
            registeredKinds: registered,
          )) {
            expect(
              available.contains(kind),
              isTrue,
              reason: '${platform.name}/${kind.name} must not advertise a '
                  'blocked runtime',
            );
          }
        }
      }

      expect(
        supportedModelKinds(TargetPlatform.linux).toSet(),
        available,
        reason: 'linux must surface every available runtime and nothing else',
      );
    });
  });
}