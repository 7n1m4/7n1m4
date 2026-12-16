// SPDX-License-Identifier: MIT

// Concrete platform-channel adapter for each native model renderer. The Dart
// side owns lifecycle and sink semantics; the platform side owns decoding,
// GPU textures and animation. The channel names declared in model_runtime.dart
// are the cross-language contract for these methods and argument keys.

import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';

import 'model_backend.dart';
import '../../speech/viseme_analyzer.dart';
import 'model_expression.dart';
import 'model_runtime.dart';
import '../../ui/model_stage.dart';
import 'model_asset_resolver.dart';

/// Calls one native renderer over a dedicated method channel.
///
/// Channel: `org.moeru.airi/anima/model/<kind>` (see [ModelRuntimeInfo]).
/// Methods: `load(path)`, `setLipSync(handle, weight)`,
/// `setEmotion(handle, tag, kind, intensity, seq, tsMs)`, `dispose(handle)`.
/// The platform may also call back `onLoadProgress(path, stage, detail)`
/// during a load; those staged events are re-emitted on [loadProgress].
/// A failed call is surfaced as [ModelBackendException], never swallowed.
class MethodChannelModelBackend implements ModelBackend {
  MethodChannelModelBackend(
    this.kind,
    this.channelName, {
    MethodChannel? channel,
  }) : _channel = channel ?? MethodChannel(channelName) {
    _channel.setMethodCallHandler(_onPlatformCall);
  }

  @override
  final ModelKind kind;
  final String channelName;
  final MethodChannel _channel;
  final StreamController<ModelLoadProgress> _progressController =
      StreamController<ModelLoadProgress>.broadcast();

  @override
  Stream<ModelLoadProgress> get loadProgress => _progressController.stream;

  Future<dynamic> _onPlatformCall(MethodCall call) async {
    if (call.method != 'onLoadProgress') {
      throw MissingPluginException(
        'No handler for platform call ${call.method} on $channelName.',
      );
    }
    final args = call.arguments;
    if (args is Map) {
      final path = args['path'];
      final stage = args['stage'];
      final detail = args['detail'];
      if (path is String && stage is String) {
        _progressController.add(
          ModelLoadProgress(
            path: path,
            stage: stage,
            detail: detail is String ? detail : '',
          ),
        );
      }
    }
    return null;
  }

  @override
  Future<NativeModelHandle> load(
    ResolvedModelAsset asset, {
    Map<String, dynamic>? options,
  }) async {
    final hasOptions = options != null && options.isNotEmpty;
    final maxFps = hasOptions ? _maxFpsOf(options) : null;
    final reply = await _call<Map<dynamic, dynamic>>('load', <String, dynamic>{
      'path': asset.path,
      'source': asset.source,
      if (hasOptions) ...<String, dynamic>{
        'optionsJson': jsonEncode(options),
        if (maxFps != null) 'maxFps': maxFps,
      },
    });
    final id = reply['handle'];
    if (id is! String || id.isEmpty) {
      throw const ModelBackendException(
        'invalid-handle',
        'The native renderer returned no model handle.',
      );
    }
    final texture = reply['textureId'];
    // The native load always mints a positive output texture id and reports it
    // as an int; `<= 0` or `AIRI_RENDER_NO_TEXTURE` (UINT32_MAX) means none was
    // minted. A missing, non-positive, or sentinel id is a failed load, not a
    // blank surface: fail loudly instead of handing the stage an invalid texture.
    if (texture is! int || texture <= 0 || texture == kAnimaRenderNoTexture) {
      throw const ModelBackendException(
        'invalid-texture',
        'The native renderer returned no texture id.',
      );
    }
    return NativeModelHandle(id, textureId: texture);
  }

  @override
  Future<void> setLipSync(NativeModelHandle handle, double weight) =>
      _call<void>('setLipSync', <String, dynamic>{
        'handle': handle.id,
        'weight': weight,
      });

  @override
  Future<void> setVisemes(
    NativeModelHandle handle,
    VisemeWeights visemes,
  ) async {
    try {
      await _channel.invokeMethod<void>('setVisemes', <String, dynamic>{
        'handle': handle.id,
        ...visemes.toJson(),
      });
    } on MissingPluginException {
      await setLipSync(handle, visemes.maxWeight);
    } on PlatformException catch (error) {
      if (const [
        'unknown-method',
        'not-implemented',
        'unimplemented',
      ].contains(error.code)) {
        await setLipSync(handle, visemes.maxWeight);
        return;
      }
      throw ModelBackendException(
        error.code.isEmpty ? 'native-error' : error.code,
        error.message ?? 'The native ${kind.name} renderer failed.',
      );
    }
  }

  @override
  Future<void> loadMotion(
    NativeModelHandle handle,
    String name,
    String assetPath,
  ) => _call<void>('loadMotion', <String, dynamic>{
    'handle': handle.id,
    'name': name,
    'assetPath': assetPath,
  });

  @override
  Future<void> playMotion(
    NativeModelHandle handle,
    String name, {
    bool? loop,
    double? crossfadeSeconds,
    double timeScale = 1.0,
  }) => _call<void>('playMotion', <String, dynamic>{
    'handle': handle.id,
    'name': name,
    'loopMode': loop == null ? -1 : (loop ? 1 : 0),
    'crossfadeSeconds': _motionOption(
      crossfadeSeconds,
      kind == ModelKind.mmd ? 0.4 : 0.5,
      60,
    ),
    'timeScale': _motionOption(timeScale, 1, 100),
  });

  @override
  Future<void> stopMotion(
    NativeModelHandle handle, {
    double fadeSeconds = 0.3,
  }) => _call<void>('stopMotion', <String, dynamic>{
    'handle': handle.id,
    'fadeSeconds': _motionOption(fadeSeconds, 0.3, 60),
  });

  static double _motionOption(double? value, double fallback, double maximum) =>
      value != null && value.isFinite ? value.clamp(0.0, maximum) : fallback;

  @override
  Future<void> setEmotion(NativeModelHandle handle, StageExpressionCue cue) =>
      _call<void>('setEmotion', <String, dynamic>{
        'handle': handle.id,
        'tag': cue.tag,
        'kind': cue.kind,
        'intensity': cue.intensity,
        'seq': cue.seq,
        'tsMs': cue.tsMs,
      });

  @override
  Future<void> setAmbientPhase(NativeModelHandle handle, double phase) =>
      _call<void>('setAmbientPhase', <String, dynamic>{
        'handle': handle.id,
        'phase': phase,
      });

  @override
  Future<void> setOptions(
    NativeModelHandle handle,
    Map<String, dynamic> options,
  ) async {
    final maxFps = _maxFpsOf(options);
    try {
      await _channel.invokeMethod<void>('setOptions', <String, dynamic>{
        'handle': handle.id,
        'optionsJson': jsonEncode(options),
        if (maxFps != null) 'maxFps': maxFps,
      });
    } on MissingPluginException {
      // No live options channel on this platform build; initial load
      // options already applied, so a missing sink is not a failure.
    } on PlatformException catch (error) {
      if (error.code == 'not-implemented' || error.code == 'unimplemented') {
        return;
      }
      throw ModelBackendException(
        error.code.isEmpty ? 'native-error' : error.code,
        error.message ?? 'The native ${kind.name} renderer failed.',
      );
    }
  }

  @override
  Future<void> dispose(NativeModelHandle handle) async {
    try {
      await _call<void>('dispose', <String, dynamic>{'handle': handle.id});
    } on ModelBackendException catch (error) {
      // ModelBackend.dispose must be idempotent; the native controller erases
      // the handle on the first dispose and reports `invalid-handle` on any
      // subsequent dispose of the same handle.
      if (error.code == 'invalid-handle') return;
      rethrow;
    }
  }

  static int? _maxFpsOf(Map<String, dynamic>? options) {
    if (options == null) return null;
    final direct = options['maxFps'];
    if (direct is int) return direct;
    final live2d = options['live2dMaxFps'];
    if (live2d is int) return live2d;
    return null;
  }

  Future<T> _call<T>(String method, Map<String, dynamic> arguments) async {
    try {
      final result = await _channel.invokeMethod<T>(method, arguments);
      return result as T;
    } on TypeError {
      // A null/wrong-typed reply (native `load` must return a map) is a
      // failed call, not a raw cast error escaping the typed contract.
      throw ModelBackendException(
        'native-error',
        'The native ${kind.name} renderer returned a malformed reply.',
      );
    } on MissingPluginException {
      throw ModelBackendException(
        'runtime-unavailable',
        'No native ${kind.name} renderer is registered on this platform.',
      );
    } on PlatformException catch (error) {
      throw ModelBackendException(
        error.code.isEmpty ? 'native-error' : error.code,
        error.message ?? 'The native ${kind.name} renderer failed.',
      );
    }
  }
}
