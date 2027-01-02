// SPDX-License-Identifier: MIT

// The Open Avatar Stage is VRM-only: Linux registers the one VRM channel and
// no other kind has a runtime entry. No GPU, no daemon, no model on disk.

import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_runtime.dart';
import 'package:anima_control/ui/model_stage.dart';

void main() {
  test('VRM is the one available runtime', () {
    final vrm = runtimeFor(ModelKind.vrm);
    expect(vrm.blocker, isNull);
    expect(vrm.isAvailable, isTrue);
    expect(vrm.licenseNote, contains('no model is bundled'));

    expect(kModelRuntimes.map((info) => info.kind), <ModelKind>[ModelKind.vrm]);
    for (final info in kModelRuntimes) {
      expect(
        info.blocker,
        isNull,
        reason: '${info.kind.name} must not be blocked',
      );
      expect(info.isAvailable, isTrue);
    }
  });

  test('supportedModelKinds on Linux is VRM-only', () {
    expect(supportedModelKinds(TargetPlatform.linux).toSet(), <ModelKind>{
      ModelKind.vrm,
    });
    expect(modelKindSupported(TargetPlatform.linux, ModelKind.vrm), isTrue);
    for (final kind in <ModelKind>[ModelKind.none, ModelKind.tachie]) {
      expect(modelKindSupported(TargetPlatform.linux, kind), isFalse);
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
    'a directly constructed missingRuntime backend still fails loudly',
    () async {
      const backend = UnavailableModelBackend(
        ModelKind.vrm,
        ModelRuntimeBlocker.missingRuntime,
      );
      expect(backend.blocker, ModelRuntimeBlocker.missingRuntime);
      await expectLater(
        backend.load(
          const ResolvedModelAsset(
            path: '/nonexistent/character.vrm',
            source: 'file',
            originalValue: 'character.vrm',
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
                'The native renderer for vrm is not available in this build.',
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
    // On Linux VRM is registered. On any other host no kind is supported, so
    // VRM stays an unavailable backend.
    if (defaultTargetPlatform != TargetPlatform.linux) {
      for (final kind in <ModelKind>[ModelKind.vrm]) {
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
    expect(registry.backendFor(ModelKind.vrm), isA<RecordingModelBackend>());
    for (final kind in <ModelKind>[ModelKind.none, ModelKind.tachie]) {
      expect(
        () => registry.backendFor(kind),
        throwsA(
          isA<ModelBackendException>().having(
            (error) => error.code,
            'code',
            'unknown-kind',
          ),
        ),
        reason: '${kind.name} has no runtime entry',
      );
    }
  });

  test('a VRM load without a platform renderer fails loudly', () async {
    final backend = ModelBackendRegistry.fromRuntimes().backendFor(
      ModelKind.vrm,
    );
    await expectLater(
      backend.load(
        const ResolvedModelAsset(
          path: '/nonexistent/character.vrm',
          source: 'file',
          originalValue: 'character.vrm',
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
