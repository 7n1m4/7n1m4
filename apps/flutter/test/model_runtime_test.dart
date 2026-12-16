// SPDX-License-Identifier: MIT

// Live2D Linux availability (`docs/design-live2d-legal-gate.md`): on Linux
// the kind loads through the user-fetched C++ Cubism SDK, so it is no longer
// hard-blocked; Cubism Core is user-fetched after accepting Live2D terms and
// never committed or bundled. `UnavailableModelBackend` with the
// `cubismLicense` blocker still fails loudly when constructed directly.
// No GPU, no daemon, no Cubism Core on disk.

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_runtime.dart';
import 'package:anima_control/ui/model_stage.dart';

void main() {
  test('the maintainer gate note states every clause of the policy', () {
    expect(kLive2DLegalGateNote, contains('maintainer'));
    expect(kLive2DLegalGateNote, contains('legal/release approval'));
    expect(kLive2DLegalGateNote, contains('3D ships first'));
    expect(kLive2DLegalGateNote, contains('after accepting the terms'));
    expect(kLive2DLegalGateNote, contains('never committed'));
  });

  test('Live2D is available on Linux through the user-fetched Cubism SDK', () {
    final live2d = runtimeFor(ModelKind.live2d);
    expect(live2d.blocker, isNull);
    expect(live2d.isAvailable, isTrue);
    expect(live2d.licenseNote, contains('user-fetched'));
    expect(live2d.licenseNote, contains('never committed'));

    for (final info in kModelRuntimes) {
      expect(
        info.blocker,
        isNull,
        reason: '${info.kind.name} must not be blocked',
      );
      expect(info.isAvailable, isTrue);
    }
  });

  test('supportedModelKinds on Linux includes all four kinds', () {
    expect(
      supportedModelKinds(TargetPlatform.linux).toSet(),
      <ModelKind>{
        ModelKind.vrm,
        ModelKind.spine,
        ModelKind.mmd,
        ModelKind.live2d,
      },
    );
    for (final kind in <ModelKind>[
      ModelKind.vrm,
      ModelKind.spine,
      ModelKind.mmd,
      ModelKind.live2d,
    ]) {
      expect(modelKindSupported(TargetPlatform.linux, kind), isTrue);
    }
  });

  test('supportedModelKinds on non-Linux platforms is empty', () {
    for (final platform in <TargetPlatform>[
      TargetPlatform.android,
      TargetPlatform.iOS,
      TargetPlatform.macOS,
      TargetPlatform.windows,
    ]) {
      expect(
        supportedModelKinds(platform),
        isEmpty,
        reason: '${platform.name} has no registered native renderer',
      );
    }
  });

  test(
    'a directly constructed cubismLicense backend still fails loudly',
    () async {
      const backend = UnavailableModelBackend(
        ModelKind.live2d,
        ModelRuntimeBlocker.cubismLicense,
      );
      expect(backend.blocker, ModelRuntimeBlocker.cubismLicense);
      await expectLater(
        backend.load(
          const ResolvedModelAsset(
            path: '/nonexistent/user-fetched/model.moc3',
            source: 'file',
            originalValue: 'model.moc3',
            fingerprint: 'test',
            byteLength: 0,
          ),
        ),
        throwsA(
          isA<ModelBackendException>()
              .having((error) => error.code, 'code', 'runtime-unavailable')
              .having(
                (error) => error.message,
                'message',
                contains('Cubism Core'),
              ),
        ),
      );
    },
  );

  test('runtime lookup throws for the unknown model kind', () {
    expect(() => runtimeFor(ModelKind.none), throwsStateError);
  });

  test('the production registry hides kinds with no backend on this host', () {
    final registry = ModelBackendRegistry.fromRuntimes(
      supportedKinds: supportedModelKinds(defaultTargetPlatform).toSet(),
      create: (info) => RecordingModelBackend(info.kind),
    );
    for (final kind in supportedModelKinds(defaultTargetPlatform)) {
      expect(registry.backendFor(kind), isA<RecordingModelBackend>());
    }
    // On Linux every kind is now registered. On any other host no kind is
    // supported, so every kind stays an unavailable backend.
    if (defaultTargetPlatform != TargetPlatform.linux) {
      for (final kind in <ModelKind>[
        ModelKind.live2d,
        ModelKind.mmd,
        ModelKind.spine,
        ModelKind.vrm,
      ]) {
        expect(
          registry.backendFor(kind),
          isA<UnavailableModelBackend>(),
          reason: '${kind.name} has no renderer on this host',
        );
      }
    }
  });

  test('a platform filter keeps only renderers registered on that host', () {
    final registry = ModelBackendRegistry.fromRuntimes(
      supportedKinds: const <ModelKind>{ModelKind.vrm},
      create: (info) => RecordingModelBackend(info.kind),
    );
    expect(
      registry.backendFor(ModelKind.vrm),
      isA<RecordingModelBackend>(),
    );
    for (final kind in <ModelKind>[
      ModelKind.live2d,
      ModelKind.mmd,
      ModelKind.spine,
    ]) {
      expect(
        registry.backendFor(kind),
        isA<UnavailableModelBackend>(),
        reason: '${kind.name} has no renderer on this host',
      );
    }
  });

  test('a Live2D load fails loudly and never yields a handle', () async {
    final backend = ModelBackendRegistry.fromRuntimes().backendFor(
      ModelKind.live2d,
    );
    await expectLater(
      backend.load(
        const ResolvedModelAsset(
          path: '/nonexistent/user-fetched/model.moc3',
          source: 'file',
          originalValue: 'model.moc3',
          fingerprint: 'test',
          byteLength: 0,
        ),
      ),
      throwsA(
        isA<ModelBackendException>().having(
          (error) => error.code,
          'code',
          'runtime-unavailable',
        ),
      ),
    );
  });
}