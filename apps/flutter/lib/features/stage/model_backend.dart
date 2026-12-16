// SPDX-License-Identifier: MIT

// The seam between the client-local stage runtime and each native renderer.
// A backend owns one loaded model and translates the small runtime vocabulary
// (load / lip-sync / emotion / ambient / dispose) into calls on the platform side. It
// knows nothing about cards, daemon RPC or asset discovery.
import 'dart:async';

import '../../speech/viseme_analyzer.dart';
import 'model_asset_resolver.dart';
import 'model_failure.dart';
import 'model_expression.dart';
import 'model_runtime.dart';
import '../../ui/model_stage.dart';

/// Identity of a loaded native model instance.
class NativeModelHandle {
  const NativeModelHandle(this.id, {this.textureId});

  final String id;

  /// Optional Flutter GPU/PlatformView texture id used by the surface widget.
  final int? textureId;
}

/// One staged progress signal from a backend load.
///
/// The frozen C ABI loads a model in opaque synchronous stages: the plugin
/// can only observe the load beginning, each texture page it mints during
/// the load, and the load finishing. Events therefore carry the asset path
/// plus a stage detail, never a percentage — no backend reports how much of
/// a model remains, and inventing one would lie to the user.
class ModelLoadProgress {
  const ModelLoadProgress({
    required this.path,
    required this.stage,
    this.detail = '',
  });

  /// Asset path the load was invoked with.
  final String path;

  /// Load stage: `begin`, `texture`, `loaded`, or `failed`.
  final String stage;

  /// Stage detail, e.g. the minted page's `512x1024` size.
  final String detail;

  /// One-line rendering for status surfaces: `basename · stage detail`.
  String get label {
    final base = path.split(RegExp(r'[/\\]')).last;
    return detail.isEmpty ? '$base · $stage' : '$base · $stage $detail';
  }
}

/// Adapter to one platform model renderer (VRM, Spine, MMD, Live2D).
abstract class ModelBackend {
  const ModelBackend();

  /// Kind this adapter can load.
  ModelKind get kind;

  /// Load [asset] and return an opaque handle. Must throw on failure; never
  /// return a handle to an unloaded model. [options], when non-empty, carries
  /// the clamped native render options (see `model_render_options.dart`).
  Future<NativeModelHandle> load(
    ResolvedModelAsset asset, {
    Map<String, dynamic>? options,
  });

  /// Apply updated native render [options] to an already-loaded [handle].
  /// Backends without a live options channel keep the default no-op below,
  /// so external/test subclasses that implement only [load] never break.
  Future<void> setOptions(
    NativeModelHandle handle,
    Map<String, dynamic> options,
  ) async {}

  /// Staged progress for loads on this backend, from `begin` through
  /// `loaded`/`failed`. Empty for backends that cannot report stages.
  Stream<ModelLoadProgress> get loadProgress;

  /// Set a continuous mouth-open weight in `[0, 1]`.
  Future<void> setLipSync(NativeModelHandle handle, double weight);

  /// Five-vowel sink; older scalar-only backends retain mouth-open fallback.
  Future<void> setVisemes(NativeModelHandle handle, VisemeWeights visemes) =>
      setLipSync(handle, visemes.maxWeight);

  /// Register a local skeletal animation under [name].
  Future<void> loadMotion(
    NativeModelHandle handle,
    String name,
    String assetPath,
  ) async {
    throw const ModelBackendException(
      'motion-unsupported',
      'This renderer does not support importing named motions.',
    );
  }

  /// Replace body playback without taking ownership of facial weights.
  Future<void> playMotion(
    NativeModelHandle handle,
    String name, {
    bool? loop,
    double? crossfadeSeconds,
    double timeScale = 1.0,
  }) async {
    throw const ModelBackendException(
      'motion-unsupported',
      'This renderer does not support named motion playback.',
    );
  }

  /// Fade body playback back to the renderer's idle pose.
  Future<void> stopMotion(
    NativeModelHandle handle, {
    double fadeSeconds = 0.3,
  }) async {
    throw const ModelBackendException(
      'motion-unsupported',
      'This renderer does not support stopping named motions.',
    );
  }

  /// Apply one expression/motion cue by semantic tag.
  Future<void> setEmotion(NativeModelHandle handle, StageExpressionCue cue);

  /// Set a continuous idle/ambient motion phase in `[0, 1]`.
  /// Backends without an ambient channel keep the default no-op below.
  Future<void> setAmbientPhase(NativeModelHandle handle, double phase);

  /// Release all native resources for [handle]. Must be idempotent.
  Future<void> dispose(NativeModelHandle handle);
}

/// A backend that cannot load anything, used when the runtime is blocked by
/// licensing or an absent native library. It reports the reason loudly so the
/// stage never paints a fabricated model.
class UnavailableModelBackend extends ModelBackend {
  const UnavailableModelBackend(this.kind, this.blocker);

  @override
  final ModelKind kind;

  final ModelRuntimeBlocker blocker;

  @override
  Future<NativeModelHandle> load(
    ResolvedModelAsset asset, {
    Map<String, dynamic>? options,
  }) async {
    throw ModelBackendException(
      'runtime-unavailable',
      blocker == ModelRuntimeBlocker.cubismLicense
          ? 'Live2D needs a user-fetched Cubism Core; the runtime is not '
                'available in this build.'
          : 'The native renderer for ${kind.name} is not available in this build.',
    );
  }

  @override
  Future<void> setOptions(
    NativeModelHandle handle,
    Map<String, dynamic> options,
  ) async {}

  @override
  Future<void> setLipSync(NativeModelHandle handle, double weight) async {}

  @override
  Future<void> setVisemes(NativeModelHandle handle, VisemeWeights visemes) =>
      setLipSync(handle, visemes.maxWeight);

  @override
  Future<void> setEmotion(
    NativeModelHandle handle,
    StageExpressionCue cue,
  ) async {}

  @override
  Future<void> setAmbientPhase(NativeModelHandle handle, double phase) async {}

  @override
  Future<void> dispose(NativeModelHandle handle) async {}

  @override
  Stream<ModelLoadProgress> get loadProgress =>
      const Stream<ModelLoadProgress>.empty();
}

/// A loud, typed native-renderer failure.
class ModelBackendException implements ModelFailure {
  const ModelBackendException(this.code, this.message);

  @override
  final String code;
  @override
  final String message;

  @override
  String toString() => 'ModelBackendException($code): $message';
}

/// Registry mapping a kind to its backend. Injected into the runtime so tests
/// substitute a recording backend without platform channels.
class ModelBackendRegistry {
  ModelBackendRegistry(Map<ModelKind, ModelBackend> backends)
    : _backends = Map<ModelKind, ModelBackend>.unmodifiable(backends);

  final Map<ModelKind, ModelBackend> _backends;

  /// Builds the default registry: unavailable adapters are still registered
  /// so a blocked kind fails loudly instead of throwing a missing-key error.
  factory ModelBackendRegistry.fromRuntimes({
    ModelBackend Function(ModelRuntimeInfo info)? create,
    Set<ModelKind>? supportedKinds,
  }) {
    final backends = <ModelKind, ModelBackend>{};
    for (final info in kModelRuntimes) {
      final blocker =
          info.blocker ??
          (supportedKinds != null && !supportedKinds.contains(info.kind)
              ? ModelRuntimeBlocker.missingRuntime
              : null);
      backends[info.kind] = blocker == null
          ? create?.call(info) ??
                UnavailableModelBackend(
                  info.kind,
                  ModelRuntimeBlocker.missingRuntime,
                )
          : UnavailableModelBackend(info.kind, blocker);
    }
    return ModelBackendRegistry(backends);
  }

  /// Merged staged progress from every registered backend. Merge
  /// subscriptions live as long as the registry (one per stage screen);
  /// there is no close hook because the registry itself is never disposed.
  Stream<ModelLoadProgress>? _mergedLoadProgress;

  Stream<ModelLoadProgress> get loadProgress =>
      _mergedLoadProgress ??= _mergeLoadProgress();

  Stream<ModelLoadProgress> _mergeLoadProgress() {
    final controller = StreamController<ModelLoadProgress>.broadcast();
    for (final backend in _backends.values) {
      backend.loadProgress.listen(controller.add, onError: controller.addError);
    }
    return controller.stream;
  }

  ModelBackend backendFor(ModelKind kind) {
    final backend = _backends[kind];
    if (backend == null) {
      throw ModelBackendException(
        'unknown-kind',
        'No native renderer is registered for ${kind.name}.',
      );
    }
    return backend;
  }
}

/// A minimal in-memory backend for widget tests. Records the exact sink calls
/// so the runtime's smoothing and cue semantics are observable without a GPU.
class RecordingModelBackend extends ModelBackend {
  RecordingModelBackend(this.kind);

  @override
  final ModelKind kind;

  final List<double> lipSyncWeights = <double>[];
  final List<VisemeWeights> visemeWeights = <VisemeWeights>[];
  final List<StageExpressionCue> emotions = <StageExpressionCue>[];
  final List<(String, String)> loadedMotions = [];
  final List<(String, bool?, double?, double)> motions = [];
  final List<double> motionStops = [];
  final List<double> ambientPhases = <double>[];
  final List<ResolvedModelAsset> loaded = <ResolvedModelAsset>[];
  final List<NativeModelHandle> disposed = <NativeModelHandle>[];

  /// Exact options map of the most recent [load] call (null when none passed).
  Map<String, dynamic>? lastLoadOptions;

  /// Exact options maps passed to [setOptions], in call order.
  final List<Map<String, dynamic>> optionsUpdates = <Map<String, dynamic>>[];

  int _next = 0;
  Future<void> Function(ResolvedModelAsset)? onLoad;
  final StreamController<ModelLoadProgress> progressController =
      StreamController<ModelLoadProgress>.broadcast();

  @override
  Stream<ModelLoadProgress> get loadProgress => progressController.stream;

  /// Emit a fake progress event, for tests driving progress consumers.
  void emitProgress(ModelLoadProgress event) => progressController.add(event);

  @override
  Future<NativeModelHandle> load(
    ResolvedModelAsset asset, {
    Map<String, dynamic>? options,
  }) async {
    lastLoadOptions = options;
    await onLoad?.call(asset);
    loaded.add(asset);
    return NativeModelHandle(
      'recording-${kind.name}-${_next++}',
      textureId: _next,
    );
  }

  @override
  Future<void> setOptions(
    NativeModelHandle handle,
    Map<String, dynamic> options,
  ) async {
    optionsUpdates.add(options);
  }

  @override
  Future<void> setLipSync(NativeModelHandle handle, double weight) async {
    lipSyncWeights.add(weight);
  }

  @override
  Future<void> setVisemes(
    NativeModelHandle handle,
    VisemeWeights visemes,
  ) async {
    visemeWeights.add(visemes);
  }

  @override
  Future<void> loadMotion(
    NativeModelHandle handle,
    String name,
    String assetPath,
  ) async {
    loadedMotions.add((name, assetPath));
  }

  @override
  Future<void> playMotion(
    NativeModelHandle handle,
    String name, {
    bool? loop,
    double? crossfadeSeconds,
    double timeScale = 1.0,
  }) async {
    motions.add((name, loop, crossfadeSeconds, timeScale));
  }

  @override
  Future<void> stopMotion(
    NativeModelHandle handle, {
    double fadeSeconds = 0.3,
  }) async {
    motionStops.add(fadeSeconds);
  }

  @override
  Future<void> setEmotion(
    NativeModelHandle handle,
    StageExpressionCue cue,
  ) async {
    emotions.add(cue);
  }

  @override
  Future<void> setAmbientPhase(NativeModelHandle handle, double phase) async {
    ambientPhases.add(phase);
  }

  @override
  Future<void> dispose(NativeModelHandle handle) async {
    disposed.add(handle);
  }
}
