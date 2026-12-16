// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../speech/lip_sync_rms_data.dart';
import 'model_expression.dart';
import 'stage_overlay_state.dart';
import 'tachie_manifest.dart';

typedef TachieImageProviderFactory = ImageProvider Function(String path);

/// Uses user-supplied images; failures remain visible instead of painting a
/// substitute portrait. `asset:` names assets packaged by the embedding app.
ImageProvider tachieImageProvider(String path) {
  final uri = Uri.parse(path);
  if (uri.scheme == 'http' || uri.scheme == 'https') return NetworkImage(path);
  if (uri.scheme == 'asset') return AssetImage(uri.path);
  return FileImage(uri.scheme == 'file' ? File.fromUri(uri) : File(path));
}

/// Loads only metadata here. Image decoding remains Flutter's ImageProvider
/// responsibility; remote sprites retain the manifest URL as their origin.
Future<TachieManifest> loadTachieManifest(String path, {AssetBundle? assetBundle}) async {
  final uri = Uri.parse(path);
  try {
    final String json;
    final Uri origin;
    if (uri.scheme == 'http' || uri.scheme == 'https') {
      final client = HttpClient();
      try {
        final response = await (await client.getUrl(uri)).close();
        if (response.statusCode != HttpStatus.ok) {
          throw const TachieManifestException('manifest-load-failed', 'The Tachie manifest could not be downloaded.');
        }
        json = await response.transform(utf8.decoder).join();
        origin = uri;
      } finally {
        client.close(force: true);
      }
    } else if (uri.scheme == 'asset') {
      json = await (assetBundle ?? rootBundle).loadString(uri.path);
      origin = uri;
    } else {
      final file = uri.scheme == 'file' ? File.fromUri(uri) : File(path);
      json = utf8.decode(await file.readAsBytes());
      origin = file.absolute.uri;
    }
    return TachieManifest.parse(json, baseUri: origin);
  } on FileSystemException {
    throw const TachieManifestException('manifest-load-failed', 'The Tachie manifest file could not be read.');
  } on IOException {
    throw const TachieManifestException('manifest-load-failed', 'The Tachie manifest could not be downloaded.');
  } on FlutterError {
    throw const TachieManifestException('manifest-load-failed', 'The Tachie manifest asset could not be read.');
  } on FormatException {
    throw const TachieManifestException('invalid-manifest', 'The Tachie manifest is not valid JSON text.');
  }
}

/// Cross-platform, client-local 2D rendering; no native renderer or GPU handle.
class TachieSpriteStage extends StatefulWidget {
  const TachieSpriteStage({
    super.key,
    required this.manifest,
    this.render,
    this.frames,
    this.actorId,
    this.imageProviderFactory = tachieImageProvider,
    this.activeOutfitLayerIds,
    this.lipSyncWeight = 0,
    this.mouthOpenThreshold = .1,
    this.idleBreathing = true,
    this.reducedMotion = false,
  });

  final TachieManifest manifest;
  final StageRenderState? render;
  final Stream<LipSyncRmsData>? frames;
  final String? actorId;
  final TachieImageProviderFactory imageProviderFactory;

  /// Null uses each manifest layer's default; an empty set hides all layers.
  final Set<String>? activeOutfitLayerIds;
  final double lipSyncWeight;
  final double mouthOpenThreshold;
  final bool idleBreathing;
  final bool reducedMotion;

  @override
  State<TachieSpriteStage> createState() => _TachieSpriteStageState();
}

class _TachieSpriteStageState extends State<TachieSpriteStage>
    with TickerProviderStateMixin {
  late final AnimationController _idle;
  late final AnimationController _motion;
  late final AnimationController _vfx;
  StreamSubscription<LipSyncRmsData>? _frames;
  Timer? _blinkTimer;
  Timer? _blinkEnd;
  bool _blinking = false;
  bool _animationsEnabled = false;
  bool _environmentAllowsMotion = false;
  String? _emotion;
  StageExpressionCue? _lastCue;
  int? _lastFrameSeq;
  double _mouth = 0;
  double _motionStrength = 0;
  double _vfxStrength = 0;

  @override
  void initState() {
    super.initState();
    _idle = AnimationController(vsync: this, duration: const Duration(seconds: 4));
    _motion = AnimationController(vsync: this, duration: const Duration(milliseconds: 500));
    _vfx = AnimationController(vsync: this, duration: const Duration(milliseconds: 650));
    _mouth = widget.lipSyncWeight;
    widget.render?.addListener(_renderChanged);
    _frames = widget.frames?.listen(_onFrame);
    _readRender();
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _environmentAllowsMotion = !(MediaQuery.maybeDisableAnimationsOf(context) ?? false) && TickerMode.valuesOf(context).enabled;
    _syncAnimations();
  }

  void _readRender() {
    final render = widget.render;
    if (render == null) return;
    final cue = render.cue;
    if (cue == null) {
      _lastCue = null;
      _emotion = null;
      _motion.reset();
      _vfx.reset();
    } else if (!identical(cue, _lastCue)) {
      _lastCue = cue;
      if (widget.actorId == null || cue.actorId == widget.actorId) {
        switch (cue.kind) {
          case 'emotion':
            _emotion = cue.tag;
          case 'motion':
            if (_animationsEnabled) {
              _motionStrength = cue.intensity;
              _motion.forward(from: 0);
            }
          case 'vfx':
            if (_animationsEnabled) {
              _vfxStrength = cue.intensity;
              _vfx.forward(from: 0);
            }
        }
      }
    }
    final frame = render.frame;
    if (frame == null) {
      _mouth = widget.lipSyncWeight;
    } else {
      _acceptFrame(frame);
    }
  }

  void _renderChanged() {
    setState(() {
      _readRender();
      _syncAnimations();
    });
  }

  bool _acceptFrame(LipSyncRmsData frame) {
    final actor = widget.actorId ?? widget.render?.actorId;
    if (actor != null && frame.actorId != actor ||
        _lastFrameSeq != null && frame.seq <= _lastFrameSeq!) {
      return false;
    }
    _lastFrameSeq = frame.seq;
    _mouth = frame.level.isFinite ? frame.level.clamp(0.0, 1.0) : 0;
    return true;
  }

  void _onFrame(LipSyncRmsData frame) {
    if (!_acceptFrame(frame)) return;
    widget.render?.applyFrame(frame);
    setState(() {});
  }

  void _syncAnimations() {
    _animationsEnabled = _environmentAllowsMotion && !widget.reducedMotion &&
        !(widget.render?.paused ?? false);
    if (_animationsEnabled && widget.idleBreathing) {
      if (!_idle.isAnimating) _idle.repeat();
    } else {
      _idle.reset();
    }
    if (!_animationsEnabled) {
      _motion.reset();
      _vfx.reset();
    }
    if (_animationsEnabled && widget.manifest.blinkSprite != null) {
      if (_blinkTimer == null && _blinkEnd == null) {
        _blinkTimer = Timer(const Duration(seconds: 4), () {
          _blinkTimer = null;
          setState(() => _blinking = true);
          _blinkEnd = Timer(const Duration(milliseconds: 140), () {
            _blinkEnd = null;
            setState(() => _blinking = false);
            _syncAnimations();
          });
        });
      }
    } else {
      _blinkTimer?.cancel();
      _blinkEnd?.cancel();
      _blinkTimer = null;
      _blinkEnd = null;
      _blinking = false;
    }
  }

  @override
  void didUpdateWidget(TachieSpriteStage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.render != widget.render) {
      oldWidget.render?.removeListener(_renderChanged);
      widget.render?.addListener(_renderChanged);
    }
    if (oldWidget.frames != widget.frames) {
      _frames?.cancel();
      _frames = widget.frames?.listen(_onFrame);
    }
    if (oldWidget.render != widget.render || oldWidget.frames != widget.frames ||
        oldWidget.actorId != widget.actorId || oldWidget.manifest != widget.manifest) {
      _lastCue = null;
      _lastFrameSeq = null;
      _emotion = null;
      _mouth = widget.lipSyncWeight;
    }
    if (oldWidget.lipSyncWeight != widget.lipSyncWeight) _mouth = widget.lipSyncWeight;
    _syncAnimations();
    _readRender();
  }

  @override
  void dispose() {
    widget.render?.removeListener(_renderChanged);
    _frames?.cancel();
    _blinkTimer?.cancel();
    _blinkEnd?.cancel();
    _idle.dispose();
    _motion.dispose();
    _vfx.dispose();
    super.dispose();
  }

  Widget _image(String path, {Color? tint}) => Image(
    key: ValueKey('tachie-sprite:$path'),
    image: widget.imageProviderFactory(path),
    fit: BoxFit.contain,
    color: tint,
    colorBlendMode: BlendMode.srcATop,
    excludeFromSemantics: true,
    errorBuilder: (context, error, stack) => Center(child: Text(
      'Tachie sprite could not be loaded: $path',
      style: TextStyle(color: Theme.of(context).colorScheme.error),
    )),
  );

  @override
  Widget build(BuildContext context) {
    if (!(widget.render?.showModel ?? true)) return const SizedBox.shrink();
    final manifest = widget.manifest;
    final expression = manifest.expressions[_emotion] ??
        manifest.expressions['neutral'] ?? manifest.baseSprite;
    final layers = manifest.outfitLayers.where((layer) =>
      widget.activeOutfitLayerIds?.contains(layer.id) ?? layer.defaultEnabled);
    final mouths = manifest.mouthSprites;
    final open = _mouth > 0 && _mouth >= widget.mouthOpenThreshold;
    final mouth = open ? mouths['open'] ??
        (mouths.isEmpty ? null : mouths.entries.where((entry) => entry.key != 'closed').firstOrNull?.value)
        : mouths['closed'];
    return Semantics(
      label: 'Tachie character',
      child: AnimatedBuilder(
        animation: Listenable.merge([_idle, _motion]),
        // Idle/motion only change placement, so image providers and layer
        // widgets are not recreated on every ambient animation tick.
        child: Stack(fit: StackFit.expand, children: [
          for (final layer in layers.where((layer) => layer.zIndex < 0)) _image(layer.path),
          AnimatedSwitcher(
            // Changing duration alone leaves an outgoing fade running.
            key: ValueKey(_animationsEnabled),
            duration: _animationsEnabled ? const Duration(milliseconds: 180) : Duration.zero,
            child: SizedBox.expand(
              key: ValueKey(expression),
              child: AnimatedBuilder(
                animation: _vfx,
                builder: (context, child) {
                  final pulse = _vfx.isAnimating ? math.sin(_vfx.value * math.pi) * _vfxStrength : 0.0;
                  final tint = pulse > 0 ? Theme.of(context).colorScheme.primary.withValues(alpha: pulse * .2) : null;
                  return _image(expression, tint: tint);
                },
              ),
            ),
          ),
          for (final layer in layers.where((layer) => layer.zIndex >= 0)) _image(layer.path),
          if (mouth != null) _image(mouth),
          if (_blinking && manifest.blinkSprite != null) _image(manifest.blinkSprite!),
        ]),
        builder: (context, child) {
          final breath = math.sin(_idle.value * math.pi * 2);
          final impulse = _motion.isAnimating ? math.sin(_motion.value * math.pi) * _motionStrength : 0.0;
          return Transform.translate(
            key: const ValueKey('tachie-placement'),
            offset: Offset(manifest.offsetX, manifest.offsetY - breath * 2 - impulse * 5),
            child: Transform.rotate(
              angle: impulse * .025,
              child: Transform.scale(
                scaleX: manifest.scale,
                scaleY: manifest.scale * (1 + breath * .003 + (open && mouths.isEmpty ? _mouth * .006 : 0)),
                alignment: Alignment.bottomCenter,
                child: child,
              ),
            ),
          );
        },
      ),
    );
  }
}

