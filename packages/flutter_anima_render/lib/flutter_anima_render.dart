// SPDX-License-Identifier: MIT

// Shared constants for the frozen native render/texture contract.
//
// The single production Dart client for the frozen method channel
// `org.moeru.airi/anima/model/<kind>` is `MethodChannelModelBackend` in the
// AIRI app (`apps/flutter/lib/features/stage/method_channel_backend.dart`),
// which owns the per-path `onLoadProgress(path, stage, detail)` stream, the
// typed `ModelBackendException` failures, and texture-id validation. This
// package deliberately carries no second load/lifecycle client: it only
// publishes the frozen channel prefix and the native no-texture sentinel so
// the app and the Linux host agree on one contract. The platform side
// (crates/anima-render/cpp/render_contract.{h,cpp}) registers one GPU texture
// per model and releases it on dispose.

/// The frozen method-channel prefix; the full channel is `<prefix><kind>`.
const String kAnimaRenderChannelPrefix = 'org.moeru.airi/anima/model/';

/// The native `AIRI_RENDER_NO_TEXTURE` sentinel (`UINT32_MAX`): a `load`
/// reply carrying this texture id minted no output surface and must be
/// treated as a failed load, never painted.
const int kAnimaRenderNoTexture = 0xFFFFFFFF;
