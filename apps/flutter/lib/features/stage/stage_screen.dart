// SPDX-License-Identifier: MIT

// Stage destination: one card's display-model surface plus the parity
// surfaces that need no native renderer — caption/subtitle overlay, background
// layers, the control-strip host and the emotion/motion cue readout.
//
// The shell picks the card; this screen supplies the production native
// backends and asset cache to [ModelStage], which owns the `cards.get` read,
// kind routing and the loud failure when the card names an unresolvable asset.
// Everything the overlays show is client-local render state; the daemon keeps
// ownership of cards, sessions and settings. The strip's `caption` button
// persists its visibility flip through `settings.set` (`captions.docking`);
// `stage` and every other catalog id route through the gated
// `control_strip.dispatch` verb (the daemon persists `stage-window.visible`
// for `stage` and rejects ids without a daemon-owned effect).

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';
import '../../legacy/stickers/sticker_overlay.dart';
import '../../legacy/stickers/sticker_placement.dart';
import '../../speech/lip_sync_rms_data.dart';
import '../../ui/app_snackbar.dart';
import '../../ui/model_stage.dart';
import 'method_channel_backend.dart';
import 'model_asset_resolver.dart';
import 'model_backend.dart';
import 'model_expression.dart';
import 'model_runtime.dart';
import 'model_stage_state.dart';
import 'presence_status_chip.dart';
import 'resource_status_island.dart';
import 'stage_atmosphere.dart';
import 'stage_background.dart';
import 'stage_capabilities_runtime.dart';
import 'stage_control_strip.dart';
import 'stage_control_strip_state.dart';
import 'stage_overlay_state.dart';
import 'stage_overlays.dart';

/// Stage destination.
class StageScreen extends StatefulWidget {
  const StageScreen({
    super.key,
    required this.client,
    this.cardId,
    this.frames,
    this.actorId,
    this.backends,
    this.resolver,
    this.cacheDirectoryProvider,
    this.background,
    this.captionStyle,
    this.boundSessionId,
    this.stripState,
    this.render,
    this.paused,
    this.resourceStatus = ModelStageStatus.none,
    this.onCapabilitiesChanged,
    this.onOutfitExpressionWeightsChanged,
    this.onOutfitMeshVisibilityChanged,
  });

  final DaemonClient client;

  /// Card to display; null renders the no-model placeholder.
  final String? cardId;

  /// Real stamped RMS frames from the local TTS pipeline, when available.
  final Stream<LipSyncRmsData>? frames;

  /// Optional actor filter for frames and emotion cues.
  final String? actorId;

  /// Optional backend registry override for embedding/tests
  final ModelBackendRegistry? backends;

  /// Optional asset resolver override for embedding/tests
  final ModelAssetResolver? resolver;

  /// Injectable model cache directory for tests; production uses the
  /// application cache directory via `path_provider`.
  final ModelCacheDirectoryProvider? cacheDirectoryProvider;

  /// Client-local backdrop; defaults to none.
  final StageBackground? background;

  /// Caption appearance; defaults to the daemon's own defaults.
  final StageCaptionStyle? captionStyle;

  /// Active chat session whose `token.delta` frames may drive captions.
  /// Null keeps the binding's self-learn fallback for callers that do not
  /// plumb the shell's session.
  final String? boundSessionId;

  /// Control-strip host state; defaults to the platform defaults.
  final StageControlStripState? stripState;

  /// Client-local render state shared with the native surface. The shell owns
  /// it so hidden stages can be paused without rebuilding the widget.
  final StageRenderState? render;

  /// Stop the ambient ticker while this stage is hidden in an IndexedStack.
  final bool? paused;

  /// Model-loading status for the delayed resource-status pill. The native
  /// runtime owns the live value; the shell supplies it when wired. `none`
  /// keeps the pill hidden with no behavior change for existing callers.
  final ModelStageStatus resourceStatus;

  /// Publishes the active model's resolver and client-local outfit state after
  /// hydration or a wardrobe change. The daemon remains the saved-data owner.
  final ValueChanged<StageCapabilitiesRuntime>? onCapabilitiesChanged;

  /// Renderer integration seams for computed outfit channels. Inactive
  /// expression channels are included at zero; inactive mesh slots at false.
  final ValueChanged<Map<String, double>>? onOutfitExpressionWeightsChanged;
  final ValueChanged<Map<String, bool>>? onOutfitMeshVisibilityChanged;

  @override
  State<StageScreen> createState() => _StageScreenState();
}

class _StageScreenState extends State<StageScreen> {
  late final ModelBackendRegistry _backends;
  late final ModelAssetResolver _resolver;
  late StageRenderState _render;
  StageRenderState? _boundRender;
  late StageControlStripState _strip;
  StageRenderStateBinding? _binding;
  StreamSubscription<LipSyncRmsData>? _frameSubscription;
  void Function()? _stripEventUnsubscribe;
  StreamSubscription<DaemonStatus>? _stripStatusSub;
  bool _wasStripConnected = false;
  int _stripLoadGen = 0;
  late ModelStageStatus _resourceStatus;
  late final StickerPlacementStore _stickers;
  Size _stickerViewport = const Size(1000, 1000);
  StageCapabilitiesRuntime _capabilities = StageCapabilitiesRuntime();
  int _capabilitiesLoadGen = 0;
  bool _outfitsOpen = false;
  StageVfxResolution? _vfx;
  Timer? _vfxTimer;
  int? _lastCapabilityCueSeq;

  @override
  void initState() {
    super.initState();
    _backends =
        widget.backends ??
        ModelBackendRegistry.fromRuntimes(
          supportedKinds: supportedModelKinds(defaultTargetPlatform).toSet(),
          create: (ModelRuntimeInfo info) =>
              MethodChannelModelBackend(info.kind, info.channelName),
        );
    _resolver =
        widget.resolver ??
        ModelAssetResolver(
          cacheDirectoryProvider: widget.cacheDirectoryProvider,
        );
    _render =
        widget.render ??
        StageRenderState(
          background: widget.background ?? StageBackground.none,
          captions: widget.captionStyle ?? const StageCaptionStyle(),
          actorId: widget.actorId,
          paused: widget.paused ?? false,
        );
    if (widget.render != null &&
        (widget.background != null ||
            widget.captionStyle != null ||
            widget.actorId != null ||
            widget.paused != null)) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || !identical(_render, widget.render)) return;
        if (widget.background != null) {
          _render.setBackground(widget.background!);
        }
        if (widget.captionStyle != null) {
          _render.setCaptionStyle(widget.captionStyle!);
        }
        if (widget.actorId != null) _render.setActorId(widget.actorId);
        if (widget.paused != null) _render.setPaused(widget.paused!);
      });
    }
    _render.addListener(_onRenderChanged);
    _resourceStatus = widget.resourceStatus;
    _strip = widget.stripState ?? StageControlStripState();
    _stickers = StickerPlacementStore();
    _boundRender = _render;
    _binding = StageRenderStateBinding(
      client: widget.client,
      state: _render,
      boundSessionId: widget.boundSessionId,
    );
    _attachStripListeners();
    if (_wasStripConnected) {
      if (widget.stripState == null) unawaited(_hydrateControlStrip());
      unawaited(_hydrateCapabilities());
    }
    final frames = widget.frames;
    if (frames != null) _frameSubscription = frames.listen(_render.applyFrame);
  }

  void _attachStripListeners() {
    _stripEventUnsubscribe?.call();
    _stripStatusSub?.cancel();
    _wasStripConnected = widget.client.snapshot.isConnected;
    _stripEventUnsubscribe = widget.client.onEvent(_onStripEvent);
    _stripStatusSub = widget.client.statusStream.listen(_onStripStatus);
  }

  void _onStripEvent(GatewayEventFrame event) {
    if (event.topic == EventTopic.emotionTag) _onCapabilityCue(event);
    if (event.topic != EventTopic.settingsChanged) return;
    final section = event.data['section'];
    if (section == 'control-strip' && widget.stripState == null) {
      unawaited(_hydrateControlStrip());
    }
    if (section == 'stage-model' || section == 'cards') {
      unawaited(_hydrateCapabilities());
    }
  }

  void _onStripStatus(DaemonStatus status) {
    final connected = status.state == DaemonConnectionState.connected;
    if (connected && !_wasStripConnected) {
      _lastCapabilityCueSeq = null;
      if (widget.stripState == null) unawaited(_hydrateControlStrip());
      unawaited(_hydrateCapabilities());
    }
    if (!connected && _wasStripConnected) {
      ++_capabilitiesLoadGen;
      _clearVfx();
    }
    _wasStripConnected = connected;
  }

  Future<void> _hydrateCapabilities() async {
    final generation = ++_capabilitiesLoadGen;
    final client = widget.client;
    final cardId = widget.cardId;
    final Map<String, dynamic> settings;
    final Map<String, dynamic>? card;
    try {
      settings = await client.settingsGet('stage-model');
      card = cardId == null || cardId.isEmpty
          ? null
          : await client.cardsGet(cardId);
    } on Object {
      // Metadata is optional: a failed read must not replace the last valid
      // resolver or invent model capabilities while the daemon is unavailable.
      return;
    }
    if (!mounted || generation != _capabilitiesLoadGen) return;
    final next = StageCapabilitiesRuntime.fromSettings(
      card: card,
      stageModel: settings,
    );
    setState(() {
      _capabilities = next;
      if (next.outfits.isEmpty) _outfitsOpen = false;
    });
    _publishCapabilities();
  }

  void _publishCapabilities() {
    widget.onCapabilitiesChanged?.call(_capabilities);
    widget.onOutfitExpressionWeightsChanged?.call(
      _capabilities.activeExpressionWeights,
    );
    widget.onOutfitMeshVisibilityChanged?.call(_capabilities.meshVisibility);
  }

  void _toggleOutfit(String id) {
    final changed = _capabilities.toggleOutfit(id);
    setState(() => _outfitsOpen = false);
    if (changed) _publishCapabilities();
  }

  void _onCapabilityCue(GatewayEventFrame event) {
    final sessionId = event.data['session_id'];
    if (widget.boundSessionId != null &&
        sessionId is String &&
        sessionId.isNotEmpty &&
        sessionId != widget.boundSessionId) {
      return;
    }
    final cue = parseExpressionCue(event.data, actorId: widget.actorId);
    if (cue == null) return;
    final previous = _lastCapabilityCueSeq;
    if (previous != null && cue.seq <= previous) return;
    _lastCapabilityCueSeq = cue.seq;
    if (cue.kind != 'emotion' && cue.kind != 'vfx') return;
    final vfx = _capabilities.resolveVfx(
      cue.tag,
      duration: _cueDuration(event.data),
    );
    if (vfx == null) return;
    _vfxTimer?.cancel();
    setState(() => _vfx = vfx);
    _vfxTimer = Timer(vfx.duration, () {
      _vfxTimer = null;
      if (mounted) setState(() => _vfx = null);
    });
  }

  Duration? _cueDuration(Map<String, dynamic> data) {
    final milliseconds = data['duration_ms'] ?? data['durationMs'];
    if (milliseconds is num && milliseconds.isFinite && milliseconds > 0) {
      return Duration(microseconds: (milliseconds * 1000).round());
    }
    final seconds = data['duration'];
    if (seconds is num && seconds.isFinite && seconds > 0) {
      return Duration(microseconds: (seconds * 1000000).round());
    }
    return null;
  }

  void _clearVfx({bool notify = true}) {
    _vfxTimer?.cancel();
    _vfxTimer = null;
    if (_vfx == null) return;
    _vfx = null;
    if (notify && mounted) setState(() {});
  }

  Future<void> _hydrateControlStrip() async {
    if (widget.stripState != null) return;
    final gen = ++_stripLoadGen;
    try {
      final raw = await widget.client.settingsGet('control-strip');
      if (!mounted || widget.stripState != null || gen != _stripLoadGen) return;
      final parsed = StageControlStripSettings.fromSettings(raw);
      setState(() {
        _strip.setEdge(parsed.strip.edge);
        _strip.setCollapsed(parsed.strip.collapsed);
        _strip.enabledButtons = Set<String>.of(parsed.strip.enabledButtons);
        if (_strip.openPanel != null && !_strip.isEnabled(_strip.openPanel!)) {
          _strip.closePanel();
        }
      });
    } on Object {
      // Fail-soft: keep existing or default strip state when unreadable.
    }
  }

  /// Retarget the caption session filter in place. The stage mounts before a
  /// chat session is chosen, so the filter must follow the shell's id. Dispose
  /// queues its unsubscribe before any await, so a session-only recreate would
  /// tear down and re-subscribe the topic; retargeting in place avoids caption
  /// churn and needless daemon RPCs.
  void _rebindSessionFilter() {
    _binding?.setBoundSessionId(widget.boundSessionId);
  }

  /// Replace the event-lane binding when its client or render surface changes.
  /// Both are fixed for a binding's lifetime, so unlike a session change these
  /// really do need a fresh subscribe.
  void _recreateBinding() {
    _binding?.dispose();
    _binding = StageRenderStateBinding(
      client: widget.client,
      state: _render,
      boundSessionId: widget.boundSessionId,
    );
  }

  @override
  void didUpdateWidget(StageScreen oldWidget) {
    super.didUpdateWidget(oldWidget);

    final clientChanged = oldWidget.client != widget.client;
    final renderChanged =
        !identical(oldWidget.render, widget.render) && widget.render != null;
    final sessionChanged = oldWidget.boundSessionId != widget.boundSessionId;

    // An injected status (tests/embeds) wins over the live runtime report.
    if (widget.resourceStatus != oldWidget.resourceStatus) {
      _resourceStatus = widget.resourceStatus;
    }

    if (oldWidget.actorId != widget.actorId) _render.setActorId(widget.actorId);
    if (widget.paused != null && oldWidget.paused != widget.paused) {
      _render.setPaused(widget.paused!);
    }
    if (renderChanged) {
      _render.removeListener(_onRenderChanged);
      if (oldWidget.render == null) _render.dispose();
      _render = widget.render!;
      _render.addListener(_onRenderChanged);
      _boundRender = _render;
      _frameSubscription?.cancel();
      _frameSubscription = widget.frames?.listen(_render.applyFrame);
      if (widget.paused != null) _render.setPaused(widget.paused!);
      if (widget.background != null) {
        _render.setBackground(widget.background!);
      }
      if (widget.captionStyle != null) {
        _render.setCaptionStyle(widget.captionStyle!);
      }
    }

    // Recreate once, after `_render` is settled, with the latest session. A
    // session-only change never reaches here: it retargets the existing
    // binding, avoiding a duplicate rebind when the render also changed.
    if (clientChanged || renderChanged) {
      _recreateBinding();
    } else if (sessionChanged) {
      _rebindSessionFilter();
    }
    if (oldWidget.background != widget.background) {
      _render.setBackground(widget.background ?? StageBackground.none);
    }
    if (oldWidget.captionStyle != widget.captionStyle) {
      _render.setCaptionStyle(widget.captionStyle ?? const StageCaptionStyle());
    }
    if (clientChanged) {
      _attachStripListeners();
    }
    if (clientChanged || oldWidget.cardId != widget.cardId) {
      _lastCapabilityCueSeq = null;
      _clearVfx(notify: false);
      _capabilities = StageCapabilitiesRuntime();
      _outfitsOpen = false;
      ++_capabilitiesLoadGen;
      if (_wasStripConnected) unawaited(_hydrateCapabilities());
    } else if (oldWidget.actorId != widget.actorId || sessionChanged) {
      _lastCapabilityCueSeq = null;
      _clearVfx(notify: false);
    }
    if (oldWidget.stripState != widget.stripState) {
      _strip = widget.stripState ?? StageControlStripState();
    }
    if ((clientChanged || oldWidget.stripState != widget.stripState) &&
        widget.stripState == null &&
        _wasStripConnected) {
      unawaited(_hydrateControlStrip());
    }
    if (oldWidget.frames != widget.frames) {
      _frameSubscription?.cancel();
      _frameSubscription = widget.frames?.listen(_render.applyFrame);
    }
  }

  @override
  void dispose() {
    ++_capabilitiesLoadGen;
    _clearVfx(notify: false);
    _stripEventUnsubscribe?.call();
    _stripEventUnsubscribe = null;
    _stripStatusSub?.cancel();
    _stripStatusSub = null;
    _boundRender?.removeListener(_onRenderChanged);
    if (_boundRender != widget.render) _boundRender?.dispose();
    _frameSubscription?.cancel();
    _binding?.dispose();
    super.dispose();
  }

  void _onRenderChanged() {
    if (mounted) setState(() {});
  }

  void _onModelStatus(ModelStageStatus status) {
    if (!mounted || widget.resourceStatus != ModelStageStatus.none) return;
    if (_resourceStatus == status) return;
    setState(() => _resourceStatus = status);
  }

  // Sticker placements are ephemeral client state (see sticker_overlay.dart);
  // the overlay sweeps expired ones itself, these callbacks only mirror
  // spawns, drags and removals into the stage tree.
  void _spawnSticker(String stickerId, Duration? duration) {
    _stickers.spawn(stickerId, duration: duration, viewport: _stickerViewport);
    if (mounted) setState(() {});
  }

  void _moveSticker(StickerPlacement placement) {
    _stickers.move(placement.instanceId, placement.x, placement.y);
    if (mounted) setState(() {});
  }

  void _removeSticker(String instanceId) {
    _stickers.remove(instanceId);
    if (mounted) setState(() {});
  }

  void _onStripAction(StageStripAction action) {
    switch (action.buttonId) {
      case '__expand':
        _strip.setCollapsed(false);
        setState(() {});
      case 'stage':
        // Vue flips `stageEnabled` (control-strip section), which gates the
        // desktop Stage window. There is no separate Flutter stage window
        // (the stage is this screen), so the daemon persists the intent in
        // `settings/stage-window.visible` via `control_strip.dispatch` and
        // this client applies only the local panel toggle. The panel flips
        // optimistically and rolls back if the daemon rejects the write, so
        // the strip never claims a state the daemon refused.
        final previousPanel = _strip.openPanel;
        _strip.togglePanel('stage');
        setState(() {});
        unawaited(_applyStripDispatch(action.buttonId, rollbackPanel: previousPanel));
      case 'caption':
        // Vue flips `captionOpen` (control-strip section), which the shell
        // mirrors into the standalone caption window. Here the caption
        // surface is the in-stage overlay, so the equivalent visibility
        // switch is the `docking` field of the daemon-owned `captions`
        // section: persist the flip through `settings.set` (a PATCH; the
        // daemon keeps the sibling keys) and apply it locally at the same
        // time so the overlay reacts without a round trip.
        final showing = _render.captionStyle.isVisible;
        // A persisted `enabled: false` with a non-none docking must also be
        // re-enabled, otherwise the next tap would flip `docking` to `none`
        // with no visible effect and the toggle would look dead.
        final enabled = showing ? null : true;
        final docking = showing
            ? 'none'
            : (_render.captionStyle.docking == StageCaptionDocking.none
                  ? 'bottom'
                  : _render.captionStyle.docking.name);
        unawaited(_applyCaptionVisibility(docking: docking, enabled: enabled));
      default:
        // Every other catalog id (`chat`, `actor`, `mic`, `atmosphere`, …)
        // has no daemon-owned effect on this client yet. Route it through
        // `control_strip.dispatch` anyway so the verb stays the single
        // dispatch surface: the daemon accepts only `stage`/`caption`
        // today and rejects the rest with a typed error, which surfaces
        // here instead of a silent no-op.
        unawaited(_applyStripDispatch(action.buttonId));
    }
  }

  /// Route one control-strip action through `control_strip.dispatch` and
  /// surface a daemon rejection. For `stage`, [rollbackPanel] restores the
  /// pre-tap panel state on failure; the daemon's persisted visibility is
  /// the source of truth and the local panel never outlives a rejection.
  Future<void> _applyStripDispatch(String buttonId, {String? rollbackPanel}) async {
    try {
      await widget.client.controlStripDispatch(buttonId);
    } on Object catch (error) {
      if (!mounted) return;
      if (buttonId == 'stage') {
        _strip.openPanel = rollbackPanel;
        setState(() {});
      }
      showAppSnackbar(
        context,
        userSafeConnectionError(error, context: 'control_strip.dispatch:$buttonId'),
      );
    }
  }

  /// Persist a `captions` docking/enabled change and mirror it into the local
  /// render state. The overlay reads `docking`/`enabled` only, so this is the
  /// whole effect of a caption-visibility toggle on this client.
  Future<void> _applyCaptionVisibility({
    required String docking,
    bool? enabled,
  }) async {
    final dockingValue = StageCaptionDocking.values.firstWhere(
      (value) => value.name == docking,
      orElse: () => StageCaptionDocking.none,
    );
    final current = _render.captionStyle;
    final next = StageCaptionStyle(
      enabled: enabled ?? current.enabled,
      docking: dockingValue,
      fontSize: current.fontSize,
      opacity: current.opacity,
      headEnabled: current.headEnabled,
      headOffsetX: current.headOffsetX,
      headOffsetY: current.headOffsetY,
      headFollowStrength: current.headFollowStrength,
    );
    _render.setCaptionStyle(next);
    if (mounted) setState(() {});
    try {
      final patch = <String, dynamic>{'docking': docking};
      if (enabled != null) patch['enabled'] = enabled;
      await widget.client.settingsSet('captions', patch);
    } on Object catch (error) {
      if (!mounted) return;
      // The daemon write is the source of truth; on failure the local toggle
      // is rolled back so the strip never claims a state the daemon rejected.
      _render.setCaptionStyle(current);
      setState(() {});
      showAppSnackbar(
        context,
        userSafeConnectionError(error, context: 'settings.set:captions'),
      );
    }
  }

  Widget _buildOutfitSwitcher() {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: <Widget>[
        Material(
          borderRadius: BorderRadius.circular(24),
          color: Theme.of(context).colorScheme.surfaceContainerHigh,
          child: InkWell(
            key: const Key('stage-outfits-switcher'),
            borderRadius: BorderRadius.circular(24),
            onTap: () => setState(() => _outfitsOpen = !_outfitsOpen),
            child: const Padding(
              padding: EdgeInsets.symmetric(horizontal: 12, vertical: 8),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: <Widget>[
                  Icon(Icons.checkroom_outlined, size: 18),
                  SizedBox(width: 6),
                  Text('Outfits'),
                ],
              ),
            ),
          ),
        ),
        if (_outfitsOpen)
          Padding(
            padding: const EdgeInsets.only(top: 6),
            child: Material(
              borderRadius: BorderRadius.circular(16),
              color: Theme.of(context).colorScheme.surfaceContainerHigh,
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 220, maxHeight: 240),
                child: SingleChildScrollView(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: <Widget>[
                      for (final outfit in _capabilities.outfits)
                        ListTile(
                          key: ValueKey<String>('stage-outfit-${outfit.id}'),
                          dense: true,
                          selected: _capabilities.isOutfitActive(outfit.id),
                          leading: Icon(
                            _capabilities.isOutfitActive(outfit.id)
                                ? Icons.check_circle_outline
                                : Icons.circle_outlined,
                            size: 18,
                          ),
                          title: Text(outfit.name),
                          subtitle: Text(outfit.type.name),
                          onTap: () => _toggleOutfit(outfit.id),
                        ),
                    ],
                  ),
                ),
              ),
            ),
          ),
      ],
    );
  }

  Color _vfxColor(String archetype) => switch (archetype) {
    'fire' => Colors.orange,
    'electric' => Colors.cyan,
    'magic' => Colors.deepPurple,
    'verdant' => Colors.green,
    _ => Theme.of(context).colorScheme.primary,
  };

  @override
  Widget build(BuildContext context) {
    final vfx = _vfx;
    final reducedMotion = MediaQuery.disableAnimationsOf(context);
    return Stack(
      fit: StackFit.expand,
      children: <Widget>[
        StageOverlays(
          state: _render,
          strip: StageControlStrip(state: _strip, onAction: _onStripAction),
          model: ModelStage(
            client: widget.client,
            cardId: widget.cardId,
            render: _render,
            backends: _backends,
            resolver: _resolver,
            cacheDirectoryProvider: widget.cacheDirectoryProvider,
            frames: widget.frames,
            actorId: widget.actorId,
            onStatus: _onModelStatus,
          ),
        ),
        if (vfx != null)
          Positioned.fill(
            child: IgnorePointer(
              child: AnimatedContainer(
                key: const Key('stage-vfx-aura'),
                duration: reducedMotion
                    ? Duration.zero
                    : const Duration(milliseconds: 180),
                decoration: BoxDecoration(
                  border: Border.all(
                    color: _vfxColor(vfx.archetype).withValues(alpha: 0.45),
                    width: 3,
                  ),
                  gradient: RadialGradient(
                    colors: <Color>[
                      Colors.transparent,
                      _vfxColor(vfx.archetype).withValues(alpha: 0.18),
                    ],
                    stops: const <double>[0.55, 1],
                  ),
                ),
              ),
            ),
          ),
        if (vfx != null)
          Positioned(
            left: 12,
            bottom: 64,
            child: IgnorePointer(
              child: DecoratedBox(
                decoration: BoxDecoration(
                  color: _vfxColor(vfx.archetype),
                  borderRadius: BorderRadius.circular(16),
                ),
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
                  child: Text(
                    'VFX ${vfx.archetype}',
                    style: const TextStyle(color: Colors.white),
                  ),
                ),
              ),
            ),
          ),
        // Sticker stack above the model/captions but below the chips; the
        // LayoutBuilder only feeds spawn scatter its viewport. The overlay
        // never persists placements and its 2s sweep owns expiry.
        Positioned.fill(
          child: LayoutBuilder(
            builder: (context, constraints) {
              _stickerViewport = constraints.biggest;
              return StickerOverlay(
                store: _stickers,
                client: widget.client,
                onMoved: _moveSticker,
                onRemoved: _removeSticker,
              );
            },
          ),
        ),
        // Top-left picker; the presence chip owns the top-right and the cue
        // badge the bottom-left of this stack.
        Positioned(
          left: 12,
          top: 12,
          // Bound the chip row so it cannot grow under the top-right
          // presence chip on narrow screens.
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 240),
            child: StageAtmosphereSelector(
              selected: _render.atmosphere,
              onChanged: (p) => _render.setAtmosphere(p),
            ),
          ),
        ),
        Positioned(
          right: 12,
          top: 12,
          child: PresenceStatusChip(client: widget.client),
        ),
        if (_capabilities.outfits.isNotEmpty)
          Positioned(left: 12, top: 56, child: _buildOutfitSwitcher()),
        ResourceStatusIsland(
          status: _resourceStatus,
          progress: _backends.loadProgress,
        ),
        Positioned(
          right: 12,
          bottom: 12,
          child: StickerSpawnButton(
            client: widget.client,
            onSpawn: _spawnSticker,
          ),
        ),
      ],
    );
  }
}
