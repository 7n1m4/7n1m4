// SPDX-License-Identifier: MIT

// Static runtime capabilities for every display-model kind. This module owns
// the licensing/support policy so the stage never silently pretends a backend
// can render an asset. No native SDK, binary, or model is bundled: the platform
// side supplies the renderer through [ModelBackend] and the user supplies the
// asset through the card descriptor or the asset resolver.
//
// The Open Avatar Stage is VRM-only: Live2D/Cubism, Spine and MMD are purged.

import 'package:flutter/foundation.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';

import '../../ui/model_stage.dart';

/// Why a backend cannot be used on this client, or null when it can.
enum ModelRuntimeBlocker {
  /// The desktop+mobile native backend is not shipped by this build.
  missingRuntime,
}

/// Static, user-facing facts about one model kind's native runtime.
class ModelRuntimeInfo {
  const ModelRuntimeInfo({
    required this.kind,
    required this.channelName,
    required this.licenseNote,
    required this.blocker,
  });

  final ModelKind kind;
  final String channelName;
  final String licenseNote;

  /// Null when this build can attempt to load the kind.
  final ModelRuntimeBlocker? blocker;

  bool get isAvailable => blocker == null;
}

/// Single source of truth for the one renderable model kind.
///
/// The Open Avatar Stage is VRM-only: the in-tree plugin registers only the
/// frozen `org.moeru.airi/anima/model/vrm` channel, and Live2D/Cubism, Spine
/// and MMD are purged. The channel name is the contract implemented by the
/// native side of this Flutter client.
const List<ModelRuntimeInfo> kModelRuntimes = <ModelRuntimeInfo>[
  ModelRuntimeInfo(
    kind: ModelKind.vrm,
    channelName: '${kAnimaRenderChannelPrefix}vrm',
    licenseNote: 'VRM assets are user-supplied; no model is bundled.',
    blocker: null,
  ),
];

/// Look up the runtime info for [kind]. Throws for an unknown kind; callers
/// route only validated [DisplayModel] values here.
ModelRuntimeInfo runtimeFor(ModelKind kind) =>
    kModelRuntimes.firstWhere((info) => info.kind == kind);

/// Model kinds whose native renderer is actually registered on [platform].
///
/// The in-tree plugin registers only the frozen VRM channel on Linux, and no
/// native renderer at all on the other targets. A kind absent here is hidden
/// from the stage's model choices instead of offering a card that can only
/// fail with `runtime-unavailable`.
///
/// Override [registeredKinds] in tests or embedding hosts that ship more
/// renderers; production derives it from the platform's plugin registrations.
List<ModelKind> supportedModelKinds(
  TargetPlatform platform, {
  Set<ModelKind>? registeredKinds,
}) {
  final registered =
      registeredKinds ??
      switch (platform) {
        TargetPlatform.linux => const <ModelKind>{ModelKind.vrm},
        _ => const <ModelKind>{},
      };
  return kModelRuntimes
      .where((info) => info.isAvailable && registered.contains(info.kind))
      .map((info) => info.kind)
      .toList(growable: false);
}

/// Whether [kind] can render on [platform] in this build.
bool modelKindSupported(
  TargetPlatform platform,
  ModelKind kind, {
  Set<ModelKind>? registeredKinds,
}) => supportedModelKinds(
  platform,
  registeredKinds: registeredKinds,
).contains(kind);
