// SPDX-License-Identifier: MIT

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_runtime.dart';
import 'package:anima_control/ui/model_stage.dart';

void main() {
  group('ModelRuntimeInfo.isAvailable', () {
    test('null blocker is available and stores fields verbatim', () {
      const info = ModelRuntimeInfo(
        kind: ModelKind.vrm,
        channelName: 'chan/vrm',
        licenseNote: 'note-vrm',
        blocker: null,
      );
      expect(info.kind, ModelKind.vrm);
      expect(info.channelName, 'chan/vrm');
      expect(info.licenseNote, 'note-vrm');
      expect(info.blocker, isNull);
      expect(info.isAvailable, isTrue);
    });

    test('each non-null blocker is unavailable', () {
      for (final blocker in ModelRuntimeBlocker.values) {
        final info = ModelRuntimeInfo(
          kind: ModelKind.live2d,
          channelName: 'chan/live2d',
          licenseNote: 'note',
          blocker: blocker,
        );
        expect(info.blocker, blocker);
        expect(info.isAvailable, isFalse, reason: blocker.name);
      }
    });

    test('blocker enum has exactly the two shipped values in order', () {
      expect(
        ModelRuntimeBlocker.values.map((b) => b.name).toList(),
        <String>['missingRuntime', 'cubismLicense'],
      );
    });
  });

  group('kModelRuntimes registry', () {
    test('contains the four renderable kinds once each, in declared order', () {
      expect(kModelRuntimes.map((i) => i.kind).toList(), <ModelKind>[
        ModelKind.vrm,
        ModelKind.spine,
        ModelKind.mmd,
        ModelKind.live2d,
      ]);
      expect(kModelRuntimes, hasLength(4));
      expect(kModelRuntimes.map((i) => i.kind).toSet(), hasLength(4));
      expect(
        kModelRuntimes.map((i) => i.kind),
        isNot(contains(ModelKind.none)),
      );
    });

    test('channel names are the frozen native contract per kind', () {
      const expected = <ModelKind, String>{
        ModelKind.vrm: 'org.moeru.airi/anima/model/vrm',
        ModelKind.spine: 'org.moeru.airi/anima/model/spine',
        ModelKind.mmd: 'org.moeru.airi/anima/model/mmd',
        ModelKind.live2d: 'org.moeru.airi/anima/model/live2d',
      };
      for (final entry in expected.entries) {
        expect(runtimeFor(entry.key).channelName, entry.value);
      }
      // Channel names are unique: kinds must never alias one channel.
      expect(
        kModelRuntimes.map((i) => i.channelName).toSet(),
        hasLength(kModelRuntimes.length),
      );
    });

    test('every shipped runtime is available with a kind-specific note', () {
      for (final info in kModelRuntimes) {
        expect(info.blocker, isNull, reason: info.kind.name);
        expect(info.isAvailable, isTrue, reason: info.kind.name);
        expect(info.licenseNote, isNotEmpty, reason: info.kind.name);
      }
      expect(runtimeFor(ModelKind.vrm).licenseNote,
          contains('no model is bundled'));
      expect(runtimeFor(ModelKind.spine).licenseNote,
          contains('Spine Runtimes License'));
      expect(runtimeFor(ModelKind.spine).licenseNote,
          contains('must match the editor export'));
      expect(runtimeFor(ModelKind.mmd).licenseNote,
          contains('redistribution-restricted'));
      final live2d = runtimeFor(ModelKind.live2d).licenseNote;
      expect(live2d, contains('user-fetched C++ Cubism SDK'));
      expect(live2d, contains('never committed or bundled'));
    });

    test('registry list is const / not growable by callers', () {
      expect(
        () => kModelRuntimes.add(kModelRuntimes.first),
        throwsUnsupportedError,
      );
    });
  });

  group('runtimeFor', () {
    test('returns the identical registry entry for each kind', () {
      for (final info in kModelRuntimes) {
        expect(runtimeFor(info.kind), same(info));
        expect(runtimeFor(info.kind).kind, info.kind);
      }
    });

    test('throws StateError for ModelKind.none (no runtime entry)', () {
      expect(() => runtimeFor(ModelKind.none), throwsStateError);
    });
  });

  group('kLive2DLegalGateNote', () {
    test('states maintainer, terms, and never-committed clauses', () {
      const note = kLive2DLegalGateNote;
      expect(note, contains('maintainer records legal/release approval'));
      expect(note, contains('3D ships first'));
      expect(note, contains('user fetches the Cubism Core from Live2D'));
      expect(note, contains('after accepting the terms'));
      expect(note, contains('never committed'));
      expect(note, contains('never committed or bundled'));
    });
  });

  group('supportedModelKinds defaults by platform', () {
    test('linux default lists all four in registry order', () {
      expect(supportedModelKinds(TargetPlatform.linux), <ModelKind>[
        ModelKind.vrm,
        ModelKind.spine,
        ModelKind.mmd,
        ModelKind.live2d,
      ]);
    });

    test('every non-linux platform, including fuchsia, defaults to empty', () {
      for (final platform in <TargetPlatform>[
        TargetPlatform.android,
        TargetPlatform.iOS,
        TargetPlatform.macOS,
        TargetPlatform.windows,
        TargetPlatform.fuchsia,
      ]) {
        expect(
          supportedModelKinds(platform),
          isEmpty,
          reason: '${platform.name} registers no native renderer',
        );
        for (final kind in <ModelKind>[
          ModelKind.vrm,
          ModelKind.spine,
          ModelKind.mmd,
          ModelKind.live2d,
          ModelKind.none,
        ]) {
          expect(modelKindSupported(platform, kind), isFalse,
              reason: '${platform.name}/${kind.name}');
        }
      }
    });

    test('linux supports each renderable kind but never none', () {
      for (final kind in <ModelKind>[
        ModelKind.vrm,
        ModelKind.spine,
        ModelKind.mmd,
        ModelKind.live2d,
      ]) {
        expect(modelKindSupported(TargetPlatform.linux, kind), isTrue,
            reason: kind.name);
      }
      expect(modelKindSupported(TargetPlatform.linux, ModelKind.none), isFalse);
    });
  });

  group('supportedModelKinds registeredKinds override', () {
    test('override wins over platform default on any platform', () {
      const onlySpine = <ModelKind>{ModelKind.spine};
      expect(
        supportedModelKinds(TargetPlatform.android,
            registeredKinds: onlySpine),
        <ModelKind>[ModelKind.spine],
      );
      expect(
        supportedModelKinds(TargetPlatform.linux,
            registeredKinds: const <ModelKind>{}),
        isEmpty,
      );
      expect(
        modelKindSupported(TargetPlatform.windows, ModelKind.mmd,
            registeredKinds: const <ModelKind>{ModelKind.mmd}),
        isTrue,
      );
      expect(
        modelKindSupported(TargetPlatform.linux, ModelKind.vrm,
            registeredKinds: const <ModelKind>{ModelKind.spine}),
        isFalse,
      );
    });

    test('result follows registry order, not the override set order', () {
      // Set literal inserts live2d first; registry order emits vrm first.
      expect(
        supportedModelKinds(
          TargetPlatform.linux,
          registeredKinds: const <ModelKind>{
            ModelKind.live2d,
            ModelKind.vrm,
          },
        ),
        <ModelKind>[ModelKind.vrm, ModelKind.live2d],
      );
    });

    test('none in the override never surfaces (no runtime entry)', () {
      expect(
        supportedModelKinds(
          TargetPlatform.android,
          registeredKinds: const <ModelKind>{ModelKind.none, ModelKind.vrm},
        ),
        <ModelKind>[ModelKind.vrm],
      );
      expect(
        modelKindSupported(
          TargetPlatform.linux,
          ModelKind.none,
          registeredKinds: const <ModelKind>{ModelKind.none},
        ),
        isFalse,
      );
    });

    test('override with all kinds preserves full registry order', () {
      expect(
        supportedModelKinds(
          TargetPlatform.iOS,
          registeredKinds: const <ModelKind>{
            ModelKind.live2d,
            ModelKind.mmd,
            ModelKind.spine,
            ModelKind.vrm,
          },
        ),
        <ModelKind>[
          ModelKind.vrm,
          ModelKind.spine,
          ModelKind.mmd,
          ModelKind.live2d,
        ],
      );
    });

    test('returned list is fixed-length (growable: false)', () {
      final kinds = supportedModelKinds(TargetPlatform.linux);
      expect(() => kinds.add(ModelKind.none), throwsUnsupportedError);
      // Operator index assignment on a fixed-length list is a language
      // truncation trap (setter invoked via the list), so exercise the
      // mutation API that actually rejects writes.
      expect(() => kinds.removeAt(0), throwsUnsupportedError);
    });

    test('empty override on linux hides even available kinds', () {
      for (final kind in ModelKind.values) {
        expect(
          modelKindSupported(TargetPlatform.linux, kind,
              registeredKinds: const <ModelKind>{}),
          isFalse,
          reason: kind.name,
        );
      }
    });
  });
}
