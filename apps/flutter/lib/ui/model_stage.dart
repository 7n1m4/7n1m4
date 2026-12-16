// SPDX-License-Identifier: MIT

// The stage's canonical routing seam, copied from the deleted Vue reference
// (`packages/stage-ui/src/components/scenes/RendererStage.vue`, web-death C3,
// `f40c2d277`): kind check
// first, then asset-presence check, then render. A card that names an asset
// this client cannot resolve fails loudly instead of falling back to a
// fabricated model. Native kinds use [NativeModelSurface]; Tachie portraits
// are composed directly in Flutter on every platform.

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';

import '../daemon_client/daemon_client.dart';
import '../features/stage/method_channel_backend.dart';
import '../features/stage/model_asset_resolver.dart';
import '../features/stage/model_backend.dart';
import '../features/stage/model_expression.dart';
import '../features/stage/model_runtime.dart';
import '../features/stage/model_stage_state.dart';
import '../features/stage/native_model_surface.dart';
import '../features/stage/stage_overlay_state.dart';
import '../features/stage/tachie_manifest.dart';
import '../features/stage/tachie_sprite_stage.dart';
import '../speech/lip_sync_rms_data.dart';

/// Display-model kinds the card schema can name.
enum ModelKind {
  none,
  vrm,
  live2d,
  mmd,
  spine,
  tachie;

  /// Wire/catalog name used by the card schema.
  String get wireName => name;

  static ModelKind fromWireName(String? name) {
    switch (name) {
      case 'none':
        return ModelKind.none;
      case 'vrm':
        return ModelKind.vrm;
      case 'live2d-zip':
      case 'live2d-directory':
        return ModelKind.live2d;
      case 'pmx-zip':
      case 'pmx-directory':
      case 'pmd':
        return ModelKind.mmd;
      case 'spine-zip':
        return ModelKind.spine;
      case 'tachie':
      case 'tachie-json':
      case 'tachie-image':
      case 'sprite-2d':
        return ModelKind.tachie;
      default:
        return ModelKind.none;
    }
  }
}

/// Where a display model's asset lives: a `file`/`url` source plus its value,
/// or a bare display-model id.
class ModelAssetRef {
  const ModelAssetRef({required this.kind, this.source, this.value});

  final ModelKind kind;

  /// `'file'`, `'url'`, or null when the descriptor carries only a value.
  final String? source;

  /// File path, URL, or display-model id.
  final String? value;

  bool get isEmpty => value == null || value!.trim().isEmpty;
}

/// The display model a card asks for, resolved from `cards.get` output.
class DisplayModel {
  const DisplayModel({
    required this.kind,
    this.asset,
    this.displayModelId,
    this.tachieManifest,
    this.activeOutfitLayerIds,
  });

  final ModelKind kind;
  final ModelAssetRef? asset;
  final String? displayModelId;
  final TachieManifest? tachieManifest;
  final Set<String>? activeOutfitLayerIds;

  static const DisplayModel none = DisplayModel(kind: ModelKind.none);

  static const String missingAssetCode = 'missing-asset';
  static const String invalidAssetCode = 'invalid-asset';
  static const String unknownModelKindCode = 'unknown-model-kind';

  /// Extracts the display model from a `cards.get` result.
  ///
  /// Recognizes the inline `extensions.airi.vrm` / `.live2d` / `.mmd` /
  /// `.spine` / `.tachie` descriptors of the card document. A card that only names a
  /// display-model id is unresolved here by design: [resolveDisplayModel] asks
  /// the daemon catalog for its asset, and an id the catalog does not know
  /// fails loudly instead of falling back to a fabricated model.
  static DisplayModel fromCard(Map<String, dynamic>? card) {
    if (card == null) return none;
    final candidates = _airiExtensions(card);
    for (final airi in candidates) {
      for (final entry in const <(ModelKind, String)>[
        (ModelKind.vrm, 'vrm'),
        (ModelKind.live2d, 'live2d'),
        (ModelKind.mmd, 'mmd'),
        (ModelKind.spine, 'spine'),
      ]) {
        final descriptor = airi[entry.$2];
        if (descriptor is Map) {
          return DisplayModel(
            kind: entry.$1,
            asset: _assetFromDescriptor(entry.$1, descriptor),
          );
        }
      }
      if (airi.containsKey('tachie')) {
        final descriptor = airi['tachie'];
        final value = descriptor is String
            ? descriptor
            : descriptor is Map ? descriptor['file'] ?? descriptor['url'] : null;
        final uri = value is String ? Uri.tryParse(value) : null;
        final isManifestFile = value is String &&
            !(descriptor is Map && descriptor.containsKey('baseSprite')) &&
            uri?.path.toLowerCase().endsWith('.json') == true;
        final outfits = airi['outfits'];
        final active = outfits is List ? Set<String>.unmodifiable(
          outfits.whereType<Map>().where((outfit) => outfit['defaultEnabled'] == true)
              .map((outfit) => outfit['id']).whereType<String>(),
        ) : null;
        return DisplayModel(
          kind: ModelKind.tachie,
          tachieManifest: isManifestFile ? null : TachieManifest.parse(descriptor),
          asset: isManifestFile ? ModelAssetRef(
            kind: ModelKind.tachie,
            source: descriptor is Map && descriptor['source'] is String
                ? descriptor['source'] as String
                : uri?.scheme == 'http' || uri?.scheme == 'https' ? 'url' : 'file',
            value: value,
          ) : null,
          activeOutfitLayerIds: active,
        );
      }
    }
    // Vue's ControlStrip writes `active_state.displayModelId` as the
    // canonical live value and mirrors it into `modules`; some cards have
    // only the active_state copy. Older cards use modules or top-level.
    final ids = <Object?>[
      for (final airi in candidates) ...<Object?>[
        (airi['active_state'] is Map)
            ? (airi['active_state'] as Map)['displayModelId']
            : null,
        (airi['modules'] is Map)
            ? (airi['modules'] as Map)['displayModelId']
            : null,
        airi['displayModelId'],
      ],
    ];
    for (final candidate in ids) {
      if (candidate is String && candidate.trim().isNotEmpty) {
        return DisplayModel(
          kind: ModelKind.none,
          asset: ModelAssetRef(kind: ModelKind.none, value: candidate),
          displayModelId: candidate,
        );
      }
    }
    return none;
  }

  /// Null when the asset is present and well-formed; otherwise the human-readable
  /// problem. Never throws.
  String? get problem {
    if (kind == ModelKind.tachie && tachieManifest != null) return null;
    if (kind == ModelKind.none) {
      final value = displayModelId ?? asset?.value;
      if (value != null && value.trim().isNotEmpty) {
        return 'Display model "$value" requires daemon catalog resolution.';
      }
      return null;
    }
    final ref = asset;
    if (ref == null || ref.isEmpty) {
      return 'Missing model asset: the card names a ${kind.name} model but no '
          'file or URL.';
    }
    final value = ref.value!.trim();
    switch (ref.source) {
      case 'url':
        final uri = Uri.tryParse(value);
        if (uri == null || (uri.scheme != 'http' && uri.scheme != 'https')) {
          return 'Invalid model asset: "$value" is not an http(s) URL.';
        }
      case 'file':
      case null:
        return null;
      default:
        return 'Invalid model asset: unknown source "${ref.source}".';
    }
    return null;
  }

  /// The [ModelStageError] code for [problem], or null when there is none.
  String? get problemCode {
    final text = problem;
    if (text == null) return null;
    if (text.startsWith('Missing model asset')) return missingAssetCode;
    if (text.startsWith('Invalid model asset')) return invalidAssetCode;
    return unknownModelKindCode;
  }

  static List<Map<dynamic, dynamic>> _airiExtensions(
    Map<String, dynamic> card,
  ) {
    // The daemon hands back the stored card document: CCv2/CCv3 wrap the body
    // in `data`, while a bare document carries `extensions` at the top level.
    // Vue merges both mirrors with root winning per field, so include both.
    final result = <Map<dynamic, dynamic>>[];
    for (final extensions in <Object?>[
      card['extensions'],
      if (card['data'] is Map) (card['data'] as Map)['extensions'],
    ]) {
      if (extensions is! Map) continue;
      final airi = extensions['airi'];
      if (airi is Map) result.add(airi);
    }
    return result;
  }

  static ModelAssetRef _assetFromDescriptor(
    ModelKind kind,
    Map<dynamic, dynamic> descriptor,
  ) {
    final file = descriptor['file'];
    final url = descriptor['url'];
    final source = descriptor['source'];
    return ModelAssetRef(
      kind: kind,
      source: source is String && source.isNotEmpty ? source : null,
      value: file is String && file.isNotEmpty
          ? file
          : url is String && url.isNotEmpty
          ? url
          : null,
    );
  }
}

Future<DisplayModel> resolveDisplayModel(DaemonClient client, DisplayModel model) async {
  final id = model.displayModelId;
  if (id == null || id.trim().isEmpty) return model;
  // F-03 / R-019: the daemon owns the curated settings catalog and this is
  // its only read seam. The client keeps local blobs (IndexedDB/presets/
  // remote cache) client-side and never merges them here, so there is no
  // client-side precedence to apply: an id resolves from the daemon catalog
  // or fails loudly. Binaries stay client-side.
  final DisplayModelDescriptor descriptor;
  try {
    descriptor = await client.displayModelResolve(id);
  } on DaemonClientException catch (e) {
    throw ModelStageError(
      e.code ?? 'display-model-unresolved',
      e.message,
    );
  }
  final kind = ModelKind.fromWireName(descriptor.format);
  if (kind == ModelKind.none) {
    throw const ModelStageError(
      'display-model-unresolved',
      'unknown model kind',
    );
  }
  final value = descriptor.file.isNotEmpty
      ? descriptor.file
      : descriptor.url.isNotEmpty
          ? descriptor.url
          : null;
  if (value == null) {
    throw const ModelStageError(
      'display-model-unresolved',
      'missing asset value',
    );
  }
  return DisplayModel(
    kind: kind,
    asset: ModelAssetRef(
      kind: kind,
      source: descriptor.source,
      value: value,
    ),
    displayModelId: descriptor.id,
  );
}

/// A loud, typed stage failure. Nothing is rendered in place of the model.
class ModelStageError implements Exception {
  const ModelStageError(this.code, this.message);

  final String code;
  final String message;

  @override
  String toString() => 'ModelStageError($code): $message';
}

/// One card's display-model surface.
///
/// Loads the card through `cards.get` (the only read seam) and routes it.
/// Renders a placeholder when the card names no model, a loud error when it
/// names an asset this client cannot resolve, and otherwise delegates to the
/// native model surface or the cross-platform [TachieSpriteStage]. This widget
/// is the sole model-stage router; render surfaces never resolve card ids.
class ModelStage extends StatefulWidget {
  const ModelStage({
    super.key,
    required this.client,
    this.cardId,
    this.backends,
    this.resolver,
    this.cacheDirectoryProvider,
    this.frames,
    this.actorId,
    this.render,
    this.onStatus,
    this.tachieImageProviderFactory = tachieImageProvider,
    this.activeOutfitLayerIds,
  });

  final DaemonClient client;

  /// Card to display. Null/empty means "no card selected".
  final String? cardId;

  /// Injectable backend registry for tests. Defaults to method-channel
  /// adapters for all four kinds in production.
  final ModelBackendRegistry? backends;

  /// Injectable asset resolver for tests.
  final ModelAssetResolver? resolver;

  /// Injectable cache-directory provider for tests; production uses the
  /// application cache directory, never `Directory.systemTemp`.
  final ModelCacheDirectoryProvider? cacheDirectoryProvider;

  /// Real stamped frames from the local TTS pipeline, when available.
  final Stream<LipSyncRmsData>? frames;

  /// Optional actor filter for frames and emotion cues.
  final String? actorId;

  /// Client-local render state shared with the stage shell's overlays. The
  /// stage shell owns it; this widget only routes the model through it.
  final StageRenderState? render;

  /// Forwarded from the native surface so the stage shell can show delayed
  /// resource-loading feedback without owning the model runtime.
  final void Function(ModelStageStatus status)? onStatus;

  final TachieImageProviderFactory tachieImageProviderFactory;
  final Set<String>? activeOutfitLayerIds;

  @override
  State<ModelStage> createState() => _ModelStageState();
}

class _ModelStageState extends State<ModelStage> {
  Future<DisplayModel>? _displayModel;
  late final ModelBackendRegistry _backends;
  late final ModelAssetResolver _resolver;

  @override
  void initState() {
    super.initState();
    _displayModel = _loadDisplayModel();
    _backends =
        widget.backends ??
        ModelBackendRegistry.fromRuntimes(
          supportedKinds: supportedModelKinds(defaultTargetPlatform).toSet(),
          create: (info) =>
              MethodChannelModelBackend(info.kind, info.channelName),
        );
    _resolver = widget.resolver ??
        ModelAssetResolver(cacheDirectoryProvider: widget.cacheDirectoryProvider);
  }

  @override
  void didUpdateWidget(ModelStage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.cardId != widget.cardId || oldWidget.client != widget.client) {
      _displayModel = _loadDisplayModel();
    }
  }

  Future<DisplayModel> _loadDisplayModel() async {
    final cardId = widget.cardId;
    if (cardId == null || cardId.isEmpty) return DisplayModel.none;
    final card = await widget.client.cardsGet(cardId);
    var displayModel = DisplayModel.fromCard(card);
    final id = displayModel.displayModelId;
    if (id != null && id.trim().isNotEmpty) {
      displayModel = await resolveDisplayModel(widget.client, displayModel);
    }
    if (displayModel.kind == ModelKind.tachie &&
        displayModel.tachieManifest == null && displayModel.problem == null) {
      final value = displayModel.asset!.value!;
      final manifest = Uri.parse(value).path.toLowerCase().endsWith('.json')
          ? await loadTachieManifest(value)
          : TachieManifest.parse(value);
      return DisplayModel(
        kind: ModelKind.tachie,
        asset: displayModel.asset,
        displayModelId: displayModel.displayModelId,
        tachieManifest: manifest,
        activeOutfitLayerIds: displayModel.activeOutfitLayerIds,
      );
    }
    return displayModel;
  }

  @override
  Widget build(BuildContext context) {
    final cardId = widget.cardId;
    if (cardId == null || cardId.isEmpty) {
      return const _NoModelPlaceholder();
    }
    return FutureBuilder<DisplayModel>(
      future: _displayModel,
      builder:
          (
            BuildContext context,
            AsyncSnapshot<DisplayModel> snapshot,
          ) {
            if (snapshot.connectionState != ConnectionState.done) {
              return const Center(child: CircularProgressIndicator());
            }
            if (snapshot.hasError) {
              final err = snapshot.error;
              if (err is ModelStageError) {
                return _LoudError(err);
              }
              if (err is TachieManifestException) {
                return _LoudError(ModelStageError(err.code, err.message));
              }
              return _LoudError(
                ModelStageError(
                  'load-failed',
                  _loadFailureMessage(err),
                ),
              );
            }
            final displayModel = snapshot.data ?? DisplayModel.none;
            final problem = displayModel.problem;
            if (problem != null) {
              return _LoudError(
                ModelStageError(displayModel.problemCode!, problem),
              );
            }
            if (displayModel.kind == ModelKind.none) {
              return const _NoModelPlaceholder();
            }
            if (displayModel.kind == ModelKind.tachie) {
              return _TachieModelSurface(
                key: ValueKey('tachie-${widget.cardId}'),
                client: widget.client,
                manifest: displayModel.tachieManifest!,
                render: widget.render,
                frames: widget.frames,
                actorId: widget.actorId,
                imageProviderFactory: widget.tachieImageProviderFactory,
                activeOutfitLayerIds: widget.activeOutfitLayerIds ?? displayModel.activeOutfitLayerIds,
              );
            }
            return NativeModelSurface(
              key: ValueKey<String>(
                '${displayModel.kind}-${displayModel.asset?.value}',
              ),
              client: widget.client,
              model: displayModel,
              backends: _backends,
              resolver: _resolver,
              frames: widget.frames,
              actorId: widget.actorId,
              render: widget.render,
              onStatus: widget.onStatus,
            );
          },
    );
  }

  /// Keeps transport internals (hosts, tokens, socket text) out of the stage:
  /// the daemon's own message is already user-safe, anything else is named by
  /// its failure kind.
  static String _loadFailureMessage(Object? error) {
    if (error is ModelStageError) return error.message;
    if (error is DaemonClientException) return error.message;
    return 'The card could not be loaded '
        '(${error?.runtimeType ?? 'unknown error'}).';
  }
}

class _TachieModelSurface extends StatefulWidget {
  const _TachieModelSurface({
    super.key,
    required this.client,
    required this.manifest,
    required this.imageProviderFactory,
    this.render,
    this.frames,
    this.actorId,
    this.activeOutfitLayerIds,
  });

  final DaemonClient client;
  final TachieManifest manifest;
  final TachieImageProviderFactory imageProviderFactory;
  final StageRenderState? render;
  final Stream<LipSyncRmsData>? frames;
  final String? actorId;
  final Set<String>? activeOutfitLayerIds;

  @override
  State<_TachieModelSurface> createState() => _TachieModelSurfaceState();
}

class _TachieModelSurfaceState extends State<_TachieModelSurface> {
  StageRenderState? _privateRender;
  void Function()? _unsubscribe;

  StageRenderState get _render => widget.render ??
      (_privateRender ??= StageRenderState(actorId: widget.actorId));

  void _onEvent(GatewayEventFrame event) {
    if (event.topic != EventTopic.emotionTag) return;
    final cue = parseExpressionCue(event.data, actorId: widget.actorId);
    if (cue != null) _render.applyCue(cue);
  }

  @override
  void initState() {
    super.initState();
    _unsubscribe = widget.client.onEvent(_onEvent);
  }

  @override
  void didUpdateWidget(_TachieModelSurface oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.actorId != widget.actorId) {
      _render.beginFollowing(actorId: widget.actorId);
    }
  }

  @override
  void dispose() {
    _unsubscribe?.call();
    _privateRender?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => TachieSpriteStage(
    manifest: widget.manifest,
    render: _render,
    frames: widget.frames,
    actorId: widget.actorId,
    imageProviderFactory: widget.imageProviderFactory,
    activeOutfitLayerIds: widget.activeOutfitLayerIds,
  );
}

class _NoModelPlaceholder extends StatelessWidget {
  const _NoModelPlaceholder();

  @override
  Widget build(BuildContext context) {
    final subtle = Theme.of(context).colorScheme.onSurfaceVariant;
    return Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          Icon(Icons.image_not_supported_outlined, size: 48, color: subtle),
          const SizedBox(height: 12),
          Text(
            'No display model',
            style: Theme.of(context).textTheme.titleMedium,
          ),
          const SizedBox(height: 4),
          Text(
            'This card does not name a model to display.',
            style: TextStyle(color: subtle),
          ),
        ],
      ),
    );
  }
}

class _LoudError extends StatelessWidget {
  const _LoudError(this.error);

  final ModelStageError error;

  @override
  Widget build(BuildContext context) {
    final colorScheme = Theme.of(context).colorScheme;
    return Center(
      child: Semantics(
        label: 'Model stage error: ${error.message}',
        child: Card(
          color: colorScheme.errorContainer,
          child: Padding(
            padding: const EdgeInsets.all(16),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Icon(Icons.error_outline, color: colorScheme.error),
                const SizedBox(width: 12),
                Flexible(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: <Widget>[
                      Text(
                        'Model stage error',
                        style: TextStyle(
                          fontWeight: FontWeight.bold,
                          color: colorScheme.error,
                        ),
                      ),
                      const SizedBox(height: 4),
                      Text(
                        error.message,
                        style: TextStyle(color: colorScheme.error),
                      ),
                      const SizedBox(height: 4),
                      Text(
                        error.code,
                        style: TextStyle(
                          color: colorScheme.error,
                          fontSize: 12,
                        ),
                      ),
                    ],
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
