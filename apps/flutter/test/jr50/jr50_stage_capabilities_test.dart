// SPDX-License-Identifier: MIT

// Deterministic unit tests for StageCapabilitiesRuntime: capability
// resolution, VFX mapping precedence, outfit hydration, base/overlay
// toggling, and composed expression/mesh state. No platform channels, no
// daemon, no Flutter widget tree.

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/stage_capabilities_runtime.dart';

Map<String, dynamic> modelWith({
  List? expressionCapabilities,
  List? motionCapabilities,
  Map<String, dynamic>? vfxMappings,
  List? outfits,
}) {
  return <String, dynamic>{
    if (expressionCapabilities != null)
      'expressionCapabilities': expressionCapabilities,
    if (motionCapabilities != null) 'motionCapabilities': motionCapabilities,
    if (vfxMappings != null) 'vfxMappings': vfxMappings,
    if (outfits != null) 'outfits': outfits,
  };
}

Map<String, dynamic> outfitRow({
  required String id,
  required StageOutfitType type,
  bool defaultEnabled = false,
  Map<String, double> expressions = const {},
  List<String> meshes = const [],
}) {
  return <String, dynamic>{
    'id': id,
    'name': id,
    'type': type == StageOutfitType.overlay ? 'overlay' : 'base',
    'defaultEnabled': defaultEnabled,
    'expressions': expressions,
    'meshes': meshes,
  };
}

void main() {
  test(
    'capability label resolves to rawKey; usable:false is blocked',
    () {
      final runtime = StageCapabilitiesRuntime(
        model: modelWith(
          expressionCapabilities: <Map<String, dynamic>>[
            <String, dynamic>{
              'rawKey': 'smile',
              'label': 'Smile',
              'usable': true,
            },
            <String, dynamic>{
              'rawKey': 'angry_face',
              'label': 'Angry',
              'usable': false,
            },
          ],
        ),
      );

      // Usable row resolves label and raw key to the same capability.
      expect(runtime.resolveExpression('Smile')?.rawKey, 'smile');
      expect(runtime.resolveExpression('smile')?.rawKey, 'smile');
      expect(runtime.resolvePlayableExpression('smile'), 'smile');

      // usable:false row is located but rejected by the playable resolver.
      final angry = runtime.resolveExpression('Angry');
      expect(angry?.rawKey, 'angry_face');
      expect(angry?.usable, isFalse);
      expect(runtime.resolvePlayableExpression('Angry'), isNull);
      expect(runtime.resolvePlayableExpression('angry_face'), isNull);

      // Unknown tag in a populated catalog resolves to nothing playable.
      expect(runtime.resolvePlayableExpression('nope'), isNull);
    },
  );

  test(
    'saved vfxMappings take precedence over defaultVfxMappings',
    () {
      // 'anger' is a default keyword for archetype 'fire'. Remap it via a saved
      // binding to archetype 'joy' so saved bindings win over defaults.
      final runtime = StageCapabilitiesRuntime(
        model: modelWith(
          vfxMappings: <String, List<String>>{
            'joy': <String>['anger'],
          },
        ),
      );

      expect(runtime.resolveVfx('anger')?.archetype, 'joy');
      expect(runtime.resolveVfx('anger')?.duration, kDefaultVfxAuraDuration);

      // Without a saved binding, defaults still apply.
      final runtimeDefault = StageCapabilitiesRuntime(model: modelWith());
      expect(runtimeDefault.resolveVfx('anger')?.archetype, 'fire');
      expect(runtimeDefault.resolveVfx('spark')?.archetype, 'electric');

      // Unknown keyword resolves to nothing.
      expect(runtimeDefault.resolveVfx('nope'), isNull);
    },
  );

  test(
    'defaultEnabled outfits activate on initialization',
    () {
      final runtime = StageCapabilitiesRuntime(
        model: modelWith(
          outfits: <Map<String, dynamic>>[
            outfitRow(
              id: 'base_a',
              type: StageOutfitType.base,
              defaultEnabled: true,
            ),
            outfitRow(
              id: 'base_b',
              type: StageOutfitType.base,
              defaultEnabled: false,
            ),
            outfitRow(
              id: 'ov1',
              type: StageOutfitType.overlay,
              defaultEnabled: false,
            ),
          ],
        ),
      );

      final active = runtime.initialActiveOutfits();
      expect(active.contains('base_a'), isTrue);
      expect(active.contains('base_b'), isFalse);
      expect(active.contains('ov1'), isFalse);

      expect(runtime.activeOutfitIds.contains('base_a'), isTrue);
      expect(runtime.activeOutfitIds.contains('base_b'), isFalse);
      expect(runtime.isOutfitActive('base_a'), isTrue);
      expect(runtime.isOutfitActive('base_b'), isFalse);
    },
  );

  test(
    'selecting a new base deactivates the previous base and keeps overlays',
    () {
      final runtime = StageCapabilitiesRuntime(
        model: modelWith(
          outfits: <Map<String, dynamic>>[
            outfitRow(
              id: 'base_a',
              type: StageOutfitType.base,
              defaultEnabled: true,
            ),
            outfitRow(
              id: 'base_b',
              type: StageOutfitType.base,
              defaultEnabled: false,
            ),
            outfitRow(
              id: 'ov1',
              type: StageOutfitType.overlay,
              defaultEnabled: false,
            ),
          ],
        ),
      );

      runtime.initialActiveOutfits();
      runtime.toggleOutfit('ov1');
      expect(runtime.activeOutfitIds.contains('ov1'), isTrue);

      final switched = runtime.toggleOutfit('base_b');
      expect(switched, isTrue);
      expect(runtime.activeOutfitIds.contains('base_b'), isTrue);
      expect(runtime.activeOutfitIds.contains('base_a'), isFalse);
      expect(runtime.activeOutfitIds.contains('ov1'), isTrue);

      // Re-selecting the active base is a no-op.
      expect(runtime.toggleOutfit('base_b'), isFalse);
    },
  );

  test(
    'toggling an overlay twice turns it on then off cleanly',
    () {
      final runtime = StageCapabilitiesRuntime(
        model: modelWith(
          outfits: <Map<String, dynamic>>[
            outfitRow(
              id: 'base_a',
              type: StageOutfitType.base,
              defaultEnabled: true,
            ),
            outfitRow(
              id: 'ov1',
              type: StageOutfitType.overlay,
              defaultEnabled: false,
            ),
          ],
        ),
      );

      runtime.initialActiveOutfits();

      expect(runtime.toggleOutfit('ov1'), isTrue);
      expect(runtime.isOutfitActive('ov1'), isTrue);
      expect(runtime.activeOutfitIds.contains('ov1'), isTrue);

      expect(runtime.toggleOutfit('ov1'), isTrue);
      expect(runtime.isOutfitActive('ov1'), isFalse);
      expect(runtime.activeOutfitIds.contains('ov1'), isFalse);
    },
  );

  test(
    'computed expression weights and mesh visibility reflect active outfits',
    () {
      final runtime = StageCapabilitiesRuntime(
        model: modelWith(
          outfits: <Map<String, dynamic>>[
            outfitRow(
              id: 'base_a',
              type: StageOutfitType.base,
              defaultEnabled: true,
              expressions: <String, double>{'happy': 1.0},
              meshes: <String>['head_smile'],
            ),
            outfitRow(
              id: 'ov_angry',
              type: StageOutfitType.overlay,
              defaultEnabled: false,
              expressions: <String, double>{'angry': 0.8},
              meshes: <String>['brow_furrow'],
            ),
          ],
        ),
      );

      runtime.initialActiveOutfits();

      expect(runtime.activeExpressionWeights['happy'], 1.0);
      expect(runtime.meshVisibility['head_smile'], isTrue);
      expect(runtime.meshVisibility['brow_furrow'], isFalse);

      runtime.toggleOutfit('ov_angry');

      expect(runtime.activeExpressionWeights['angry'], 0.8);
      expect(runtime.meshVisibility['brow_furrow'], isTrue);
      expect(runtime.meshVisibility['head_smile'], isTrue);
    },
  );
}
