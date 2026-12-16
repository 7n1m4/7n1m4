// SPDX-License-Identifier: MIT

// Static runtime capabilities for every display-model kind. This module owns
// the licensing/support policy so the stage never silently pretends a backend
// can render an asset. No native SDK, binary, or model is bundled: the platform
// side supplies the renderer through [ModelBackend] and the user supplies the
// asset through the card descriptor or the asset resolver.
//
// Live2D on Linux uses the user-fetched C++ Cubism SDK: the user downloads
// Cubism Core / the SDK after accepting Live2D's terms and points
// `AIRI_CUBISM_NATIVE_DIR` / `AIRI_CUBISM_CORE_LIB` at it; nothing here
// downloads, bundles or commits a Cubism Core.

import 'package:flutter/foundation.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';

import '../../ui/model_stage.dart';

/// Why a backend cannot be used on this client, or null when it can.
enum ModelRuntimeBlocker {
  /// The desktop+mobile native backend is not shipped by this build.
  missingRuntime,

  /// Cubism Core must be fetched and accepted by the user (never committed).
  ///
  /// Kept for existing callers/tests that reference the gate; the Live2D
  /// runtime entry no longer hard-blocks on it. The user fetches the Cubism
  /// Core from Live2D after accepting the terms; the core is never committed
  /// or bundled.
  cubismLicense,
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

/// Single source of truth for the four model kinds.
///
/// The values mirror the in-tree Rust references: VRM/MMD are 3D, Spine is 2D,
/// Live2D requires a user-fetched Cubism Core (`design-flutter-godot-pivot.md`
/// decisions 4/A and the licensing gate). The channel names are the contract
/// implemented by the native side of this Flutter client.
const List<ModelRuntimeInfo> kModelRuntimes = <ModelRuntimeInfo>[
  ModelRuntimeInfo(
    kind: ModelKind.vrm,
    channelName: '${kAnimaRenderChannelPrefix}vrm',
    licenseNote: 'VRM assets are user-supplied; no model is bundled.',
    blocker: null,
  ),
  ModelRuntimeInfo(
    kind: ModelKind.spine,
    channelName: '${kAnimaRenderChannelPrefix}spine',
    licenseNote:
        'Spine Runtimes License applies to the native runtime; '
        'export version must match the editor export.',
    blocker: null,
  ),
  ModelRuntimeInfo(
    kind: ModelKind.mmd,
    channelName: '${kAnimaRenderChannelPrefix}mmd',
    licenseNote:
        'PMX/VMD models are usually redistribution-restricted; '
        'assets are user-supplied.',
    blocker: null,
  ),
  ModelRuntimeInfo(
    kind: ModelKind.live2d,
    channelName: '${kAnimaRenderChannelPrefix}live2d',
    licenseNote:
        'Live2D on Linux uses the user-fetched C++ Cubism SDK: Cubism Core '
        'is downloaded by the user after accepting Live2D terms and is never '
        'committed or bundled.',
    blocker: null,
  ),
];

/// Maintainer owns approval, 3D ships first, hard-blocked until review,
/// user-fetched after terms, never committed.
const String kLive2DLegalGateNote =
    'Live2D is hard-blocked until the maintainer records legal/release '
    'approval (`docs/design-live2d-legal-gate.md`). 3D ships first; the user '
    'fetches the Cubism Core from Live2D after accepting the terms; the core is '
    'never committed. Cubism Core is user-fetched after accepting Live2D '
    'terms and is never committed or bundled.';

/// Look up the runtime info for [kind]. Throws for an unknown kind; callers
/// route only validated [DisplayModel] values here. Live2D on Linux loads
/// through the user-fetched Cubism SDK; see `docs/design-live2d-legal-gate.md`.
ModelRuntimeInfo runtimeFor(ModelKind kind) =>
    kModelRuntimes.firstWhere((info) => info.kind == kind);

/// Model kinds whose native renderer is actually registered on [platform].
///
/// The in-tree plugin registers the frozen VRM, Spine, MMD and Live2D
/// channels on Linux, and no native renderer at all on the other targets. A
/// kind absent here is hidden from the stage's model choices instead of
/// offering a card that can only fail with `runtime-unavailable`.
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
        TargetPlatform.linux => const <ModelKind>{
          ModelKind.vrm,
          ModelKind.spine,
          ModelKind.mmd,
          ModelKind.live2d,
        },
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
