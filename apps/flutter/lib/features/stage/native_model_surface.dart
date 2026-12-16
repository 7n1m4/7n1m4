// SPDX-License-Identifier: MIT

// The Flutter surface for one loaded native model. It owns only client-local
// render state: the DaemonClient supplies `cards.get` and the `emotion.tag`
// lane, the resolver provides a local file, and the native side draws into the
// texture id returned by the backend.

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter/scheduler.dart';

import 'model_asset_resolver.dart';
import 'model_backend.dart';
import 'model_expression.dart';
import 'model_failure.dart';
import 'model_render_options.dart';
import 'model_stage_runtime.dart';
import 'model_stage_state.dart';
import 'stage_overlay_state.dart';
import 'stage_overlays.dart';
import '../../daemon_client/daemon_client.dart';
import '../../speech/lip_sync_rms_data.dart';
import '../../ui/model_stage.dart';

/// Renders [model] with an injected native backend registry.
///
/// [frames], when provided, must be real `LipSyncRmsData` from the local TTS
/// pipeline (`LipSyncController.frames`). No frames are fabricated and no
/// model is painted until the native handle is ready.
class NativeModelSurface extends StatefulWidget {
  const NativeModelSurface({
    super.key,
    required this.client,
    required this.model,
    required this.backends,
    required this.resolver,
    this.frames,
    this.actorId,
    this.render,
    this.onStatus,
  });

  final DaemonClient client;
  final DisplayModel model;
  final ModelBackendRegistry backends;
  final ModelAssetResolver resolver;

  /// Real stamped RMS frames from the local TTS pipeline, when available.
  final Stream<LipSyncRmsData>? frames;

  /// Optional actor filter for frames and emotion cues.
  final String? actorId;

  /// Client-local render state shared with the stage shell's overlays. When
  /// null the surface keeps a private one.
  final StageRenderState? render;

  /// Notified on every client-local model-stage status transition so the
  /// stage shell can drive the delayed resource-status island.
  final void Function(ModelStageStatus status)? onStatus;

  @override
  State<NativeModelSurface> createState() => _NativeModelSurfaceState();
}

class _NativeModelSurfaceState extends State<NativeModelSurface>
    with SingleTickerProviderStateMixin {
  late final ModelStageRuntime _runtime;
  Ticker? _ambientTicker;
  Duration _elapsedAtStart = Duration.zero;
  Duration _runtimeElapsed = Duration.zero;
  StreamSubscription<LipSyncRmsData>? _frameSubscription;
  void Function()? _unsubscribe;
  StageRenderState? _privateRender;
  ModelStageSnapshot _snapshot = const ModelStageSnapshot(
    status: ModelStageStatus.resolving,
  );
  ModelPlacement _placement = const ModelPlacement.identity();

  // Guarded settings reads: bumped per load; stale replies never overwrite
  // a newer model load.
  int _loadGeneration = 0;

  StageRenderState get _render =>
      widget.render ??
      (_privateRender ??= StageRenderState(actorId: widget.actorId));

  @override
  void initState() {
    super.initState();
    // Mount-time only: this runs inside initState, so it must not notify.
    _render.setActorId(widget.actorId, notify: false);
    _render.addListener(_syncAmbientTicker);
    _runtime = ModelStageRuntime(
      resolver: widget.resolver,
      backends: widget.backends,
      onChanged: _onChanged,
    );
    _unsubscribe = widget.client.onEvent(_onEvent);
    final frames = widget.frames;
    if (frames != null) {
      _frameSubscription = frames.listen(_onFrame);
    }
    unawaited(_loadWithOptions(widget.model));
    _syncAmbientTicker();
  }

  String? get _modelKey =>
      widget.model.displayModelId ?? widget.model.asset?.value;

  Future<Map<String, dynamic>?> _getSection(String section) async {
    try {
      return await widget.client.settingsGet(section);
    } on Object catch (_) {
      return null;
    }
  }

  ModelRenderConfig _configFor(
    ModelKind kind,
    Map<String, dynamic>? kindJson,
    Map<String, dynamic>? positioningJson,
  ) {
    final modelKey = _modelKey;
    return switch (kind) {
      ModelKind.spine => parseSpineOptions(
        kindJson,
        positioningJson,
        modelKey: modelKey,
      ),
      ModelKind.mmd => parseMmdOptions(
        kindJson,
        positioningJson,
        modelKey: modelKey,
      ),
      ModelKind.live2d => parseLive2dOptions(
        kindJson,
        positioningJson,
        modelKey: modelKey,
      ),
      _ => ModelRenderConfig(
        nativeOptions: const <String, dynamic>{},
        placement: parseVrmPlacement(positioningJson, modelKey: modelKey),
        maxFps: 0,
      ),
    };
  }

  Future<void> _loadWithOptions(DisplayModel model) async {
    final generation = ++_loadGeneration;
    final section = settingsSectionForKind(model.kind);
    final positioningFuture = _getSection('positioning');
    final kindFuture = section == null ? null : _getSection(section);
    final positioningJson = await positioningFuture;
    final kindJson = kindFuture == null ? null : await kindFuture;
    if (!mounted || generation != _loadGeneration) return;
    final config = _configFor(model.kind, kindJson, positioningJson);
    if (mounted && generation == _loadGeneration) {
      setState(() => _placement = config.placement);
    }
    await _runtime.load(
      model,
      options: config.nativeOptions.isEmpty ? null : config.nativeOptions,
    );
  }

  Future<void> _refreshOptionsFromSettings() async {
    final generation = _loadGeneration;
    final kind = widget.model.kind;
    final section = settingsSectionForKind(kind);
    final positioningFuture = _getSection('positioning');
    final kindFuture = section == null ? null : _getSection(section);
    final positioningJson = await positioningFuture;
    final kindJson = kindFuture == null ? null : await kindFuture;
    if (!mounted || generation != _loadGeneration) return;
    final config = _configFor(kind, kindJson, positioningJson);
    setState(() => _placement = config.placement);
    try {
      await _runtime.setOptions(config.nativeOptions);
    } on Object catch (error) {
      debugPrint('NativeModelSurface setOptions error: $error');
    }
  }

  void _onAmbientTick(Duration elapsed) {
    _runtimeElapsed = _elapsedAtStart + elapsed;
    _render.tickAmbient(_runtimeElapsed);
    unawaited(
      _runtime
          .ambient(_render.idlePhase, elapsed: _runtimeElapsed)
          .catchError((Object error, StackTrace stack) {
            debugPrint('NativeModelSurface ambient error: $error');
          }),
    );
  }

  void _syncAmbientTicker() {
    if (_snapshot.status == ModelStageStatus.ready && !_render.paused) {
      _ambientTicker ??= createTicker(_onAmbientTick);
      if (!_ambientTicker!.isActive) {
        // Flutter resets elapsed to zero at each start. Exclude paused time
        // while keeping the runtime's ambient timestamps monotonic.
        _elapsedAtStart = _render.ambientElapsed > _runtimeElapsed
            ? _render.ambientElapsed
            : _runtimeElapsed;
        _ambientTicker!.start();
      }
    } else if (_ambientTicker?.isActive ?? false) {
      _ambientTicker!.stop();
    }
  }

  @override
  void didUpdateWidget(NativeModelSurface oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.render != widget.render) {
      final previous = oldWidget.render ?? _privateRender!;
      previous.removeListener(_syncAmbientTicker);
      _ambientTicker?.stop();
      _render.addListener(_syncAmbientTicker);
      _syncAmbientTicker();
    }
    if (oldWidget.client != widget.client) {
      _unsubscribe?.call();
      _unsubscribe = widget.client.onEvent(_onEvent);
    }
    if (oldWidget.actorId != widget.actorId) {
      _render.beginFollowing(actorId: widget.actorId);
    }
    if (oldWidget.model.kind != widget.model.kind ||
        oldWidget.model.asset?.value != widget.model.asset?.value ||
        oldWidget.model.displayModelId != widget.model.displayModelId) {
      unawaited(_loadWithOptions(widget.model));
    }
    if (oldWidget.frames != widget.frames) {
      _frameSubscription?.cancel();
      _frameSubscription = widget.frames?.listen(_onFrame);
    }
  }

  @override
  void dispose() {
    _render.removeListener(_syncAmbientTicker);
    _ambientTicker?.dispose();
    _ambientTicker = null;
    _frameSubscription?.cancel();
    _unsubscribe?.call();
    unawaited(
      _runtime.dispose().catchError((Object error, StackTrace stack) {
        debugPrint('NativeModelSurface dispose error: $error');
      }),
    );
    // The shared render state belongs to the stage shell; only a private one
    // is owned here.
    _privateRender?.dispose();
    super.dispose();
  }

  void _onChanged(ModelStageSnapshot snapshot) {
    if (!mounted) return;
    setState(() => _snapshot = snapshot);
    widget.onStatus?.call(snapshot.status);
    _syncAmbientTicker();
  }

  void _onFrame(LipSyncRmsData frame) {
    _render.applyFrame(frame);
    unawaited(
      _runtime
          .lipSync(frame, actorId: widget.actorId)
          .catchError((Object error, StackTrace stack) {
            debugPrint('NativeModelSurface lipSync error: $error');
          }),
    );
  }

  void _onEvent(GatewayEventFrame event) {
    if (event.topic == EventTopic.settingsChanged) {
      final section = event.data['section'];
      final kindSection = settingsSectionForKind(widget.model.kind);
      if (section == 'positioning' ||
          (kindSection != null && section == kindSection)) {
        unawaited(_refreshOptionsFromSettings());
      }
      return;
    }
    if (event.topic != EventTopic.emotionTag) return;
    final cue = parseExpressionCue(event.data, actorId: widget.actorId);
    if (cue == null) return;
    _render.applyCue(cue);
    unawaited(
      _runtime.emotion(cue).catchError((Object error, StackTrace stack) {
        debugPrint('NativeModelSurface emotion error: $error');
      }),
    );
  }

  @override
  Widget build(BuildContext context) {
    return switch (_snapshot.status) {
      ModelStageStatus.failed => _Failure(snapshot: _snapshot),
      ModelStageStatus.ready => _Ready(
        snapshot: _snapshot,
        render: _render,
        placement: _placement,
      ),
      ModelStageStatus.none ||
      ModelStageStatus.resolving ||
      ModelStageStatus.loading => const Center(
        child: CircularProgressIndicator(),
      ),
    };
  }
}

class _Ready extends StatelessWidget {
  const _Ready({
    required this.snapshot,
    required this.render,
    this.placement = const ModelPlacement.identity(),
  });

  final ModelStageSnapshot snapshot;
  final StageRenderState render;
  final ModelPlacement placement;

  @override
  Widget build(BuildContext context) {
    final handle = snapshot.handle!;
    final textureId = handle.textureId;
    final subtle = Theme.of(context).colorScheme.onSurfaceVariant;
    return Semantics(
      label: 'Native model ready',
      child: Stack(
        fit: StackFit.expand,
        children: <Widget>[
          if (textureId != null)
            if (placement.isIdentity)
              SizedBox.expand(child: Texture(textureId: textureId))
            else
              Transform.translate(
                offset: Offset(placement.x, placement.y),
                child: Transform.scale(
                  scale: placement.scale,
                  alignment: Alignment.center,
                  child: SizedBox.expand(child: Texture(textureId: textureId)),
                ),
              )
          else
            Center(
              child: Icon(Icons.view_in_ar_outlined, size: 96, color: subtle),
            ),
          // Always mounted: the readout is 'mouth N%' until a cue arrives.
          StageCueBadge(state: render),
        ],
      ),
    );
  }
}

class _Failure extends StatelessWidget {
  const _Failure({required this.snapshot});

  final ModelStageSnapshot snapshot;

  String _message(Object? error) {
    final base = error is ModelFailure
        ? error.message
        : 'The native model could not be loaded '
              '(${error?.runtimeType ?? 'unknown error'}).';
    if (base.contains('Cubism Core not present')) {
      return '$base Download the Live2D Cubism SDK for Native after '
          'accepting Live2D terms and set AIRI_CUBISM_NATIVE_DIR or '
          'AIRI_CUBISM_CORE_LIB.';
    }
    return base;
  }

  @override
  Widget build(BuildContext context) {
    final colorScheme = Theme.of(context).colorScheme;
    return Center(
      child: Semantics(
        label: 'Model stage error: ${_message(snapshot.error)}',
        child: Card(
          color: colorScheme.errorContainer,
          child: Padding(
            padding: const EdgeInsets.all(16),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: <Widget>[
                Icon(Icons.error_outline, color: colorScheme.error),
                const SizedBox(width: 12),
                Flexible(
                  child: Text(
                    _message(snapshot.error),
                    style: TextStyle(color: colorScheme.error),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
