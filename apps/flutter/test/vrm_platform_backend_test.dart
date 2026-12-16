// SPDX-License-Identifier: MIT

// Desktop-platform gate for the native VRM renderer.
//
// A real `flutter run -d linux` registers `flutter_anima_render` through
// `linux/flutter/generated_plugin_registrant.cc`, so the frozen
// `org.moeru.airi/anima/model/vrm` channel has a native handler instead of
// failing with `runtime-unavailable`. These tests cover the parts of that
// registration that are client-visible and otherwise untested:
//
//   * the Dart package's channel prefix is the exact prefix of the frozen
//     per-kind channel names the stage routes on, and every kind the stage can
//     load has exactly one channel derived from it (no kind falls through to
//     the missing-plugin path by construction),
//   * the desktop hosts CMake- and Xcode-side reference the plugin by the
//     `pluginClass` its `pubspec.yaml` declares for that OS, and the Linux
//     host actually reaches it through the generated registrant,
//   * a kind whose platform never registered fails loudly with a typed error
//     and never invents a texture id,
//   * a platform that mints the output id hands it back through `load` and
//     releases it exactly once on `dispose`,
//   * the Linux plugin source really registers the frozen channel and mints
//     every texture id through the Flutter texture registrar (a source-level
//     gate, because a headless test cannot load a real engine texture).
//
// What this file cannot prove is a GPU frame: that needs a real engine and a
// real display. The Rust half (`crates/anima-render/tests/vrm_desktop_integration.rs`)
// proves the frozen C ABI renders the bundled `AvatarSample_A.vrm`, the Dart
// half (`vrm_desktop_integration_test.dart`) proves the stage drives the
// channel, and `flutter build linux --debug` proves the plugin compiles and
// links against the frozen C ABI.

import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';
import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_runtime.dart';
import 'package:anima_control/ui/model_stage.dart';

/// Repository root: this file lives in `apps/flutter/test`. Under `flutter test`
/// the cwd is the app root (`apps/flutter`), so the repo root is two levels up.
final Directory _repoRoot = Directory.current.parent.parent;

String _read(String relativePath) => File(
  '${_repoRoot.path}${Platform.pathSeparator}${relativePath.replaceAll('/', Platform.pathSeparator)}',
).readAsStringSync();

/// The `pluginClass` the package's `pubspec.yaml` declares per desktop OS.
Map<String, String> _declaredPluginClasses() {
  final lines = _read('packages/flutter_anima_render/pubspec.yaml').split('\n');
  final declared = <String, String>{};
  for (var i = 0; i < lines.length; i++) {
    final os = RegExp(r'^ {6}(linux|windows|macos):\s*$').firstMatch(lines[i]);
    if (os == null) continue;
    final pluginClass = RegExp(r'^\s*pluginClass:\s*(\S+)').firstMatch(lines[i + 1]);
    if (pluginClass == null) continue;
    declared[os.group(1)!] = pluginClass.group(1)!;
  }
  return declared;
}

ModelKind _kindForName(String name) =>
    ModelKind.values.firstWhere((kind) => kind.name == name);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('every stage kind has exactly one channel under the frozen prefix', () {
    const kinds = <String>['vrm', 'spine', 'mmd', 'live2d'];
    final channels = kinds
        .map((kind) => '$kAnimaRenderChannelPrefix$kind')
        .toList();
    expect(channels.toSet().length, kinds.length);
    for (final channel in channels) {
      expect(channel, startsWith('org.moeru.airi/anima/model/'));
    }
    // The channel name is the only thing that selects a native backend; a
    // typo would silently route to a missing-plugin error rather than to the
    // wrong renderer. The app's MethodChannelModelBackend is the sole Dart
    // client of this prefix (the package publishes only shared constants).
    for (final kind in kinds) {
      expect(
        runtimeFor(_kindForName(kind)).channelName,
        '$kAnimaRenderChannelPrefix$kind',
      );
    }
  });

  test('the Linux host reaches the plugin through the generated registrant', () {
    final pubspec = _read('packages/flutter_anima_render/pubspec.yaml');
    final registrant = _read('apps/flutter/linux/flutter/generated_plugin_registrant.cc');
    final pluginClass = _declaredPluginClasses()['linux'];
    expect(pluginClass, isNotNull);
    expect(
      registrant,
      contains('#include <flutter_anima_render/flutter_anima_render_plugin.h>'),
    );
    expect(registrant, contains('flutter_anima_render_plugin_register_with_registrar'));
    expect(pubspec, contains('linux:\n        pluginClass: $pluginClass'));
  });

  test('hosts without the plugin are not advertised as model renderers', () {
    final declared = _declaredPluginClasses();
    expect(declared.keys.toSet(), <String>{'linux'});

    final windowsPlugin = _read('apps/flutter/windows/flutter/generated_plugins.cmake');
    expect(windowsPlugin, isNot(contains('flutter_anima_render')));

    final macosRegistrant = _read('apps/flutter/macos/Flutter/GeneratedPluginRegistrant.swift');
    expect(macosRegistrant, isNot(contains('FlutterAnimaRenderPlugin')));

    for (final kind in <ModelKind>[
      ModelKind.vrm,
      ModelKind.live2d,
      ModelKind.mmd,
      ModelKind.spine,
    ]) {
      expect(
        modelKindSupported(TargetPlatform.macOS, kind),
        isFalse,
        reason: 'macOS has no registered renderer for ${kind.name}',
      );
    }
  });

  test('a kind whose platform never registered fails loudly, never fakes a texture', () async {
    const channelName = '${kAnimaRenderChannelPrefix}vrm-unregistered';
    const channel = MethodChannel(channelName);
    final messenger = TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, null);
    addTearDown(() {
      messenger.setMockMethodCallHandler(channel, null);
      channel.setMethodCallHandler(null);
    });

    final backend = MethodChannelModelBackend(
      ModelKind.vrm,
      channelName,
      channel: channel,
    );
    const asset = ResolvedModelAsset(
      path: '/models/AvatarSample_A.vrm',
      source: 'file',
      originalValue: '/models/AvatarSample_A.vrm',
      fingerprint: 'synthetic',
      byteLength: 1,
    );
    await expectLater(
      backend.load(asset),
      throwsA(
        isA<ModelBackendException>()
            .having((e) => e.code, 'code', 'runtime-unavailable'),
      ),
    );
  });

  test('the Linux plugin registers the frozen channel and mints every texture id', () {
    final pluginSource = _read(
      'packages/flutter_anima_render/linux/flutter_anima_render_plugin.cc',
    );
    final controllerSource = _read(
      'packages/flutter_anima_render/linux/plugin_controller.cc',
    );
    // The channel prefix and VRM kind live in the pure controller seam,
    // registered by the GTK plugin shell, and answered by the frozen method set.
    expect(controllerSource, contains('"org.moeru.airi/anima/model/"'));
    expect(controllerSource, contains('return "vrm";'));
    expect(pluginSource, contains('register_kind(self, anima::ModelKind::kVrm)'));
    for (final method in <String>[
      'load',
      'setLipSync',
      'setEmotion',
      'setAmbientPhase',
      'dispose',
    ]) {
      expect(controllerSource, contains('method == "$method"'));
    }
    // Every texture id comes from the platform's registrar, and the plugin
    // never fabricates one: the only id source is fl_texture_get_id.
    expect(pluginSource, contains('fl_texture_registrar_register_texture'));
    expect(pluginSource, contains('fl_texture_get_id'));
    expect(pluginSource, contains('fl_texture_registrar_unregister_texture'));
    expect(pluginSource, isNot(contains('textureId = 0')));
    // The one load-progress payload the Dart client consumes.
    expect(pluginSource, contains('"path"'));
    expect(pluginSource, contains('"stage"'));
    expect(pluginSource, contains('"detail"'));
    // The backend is created with the plugin's own register/release callbacks.
    expect(pluginSource, contains('airi_render_create('));
    expect(pluginSource, contains('platform_register_texture'));
    expect(pluginSource, contains('platform_release_texture'));
    // The output page is pumped into the platform texture on a timer.
    expect(pluginSource, contains('mark_texture_frame_available'));
    // Staged load progress is emitted on the same frozen channel: begin,
    // one event per texture page minted during the load, loaded/failed.
    expect(pluginSource, contains('fl_method_channel_invoke_method'));
    expect(pluginSource, contains('"onLoadProgress"'));
    expect(pluginSource, contains('"begin"'));
    expect(pluginSource, contains('"texture"'));
    expect(pluginSource, contains('"loaded"'));
    expect(pluginSource, contains('"failed"'));
    expect(pluginSource, contains('g_timeout_add'));
  });

  test('only kinds with a registered platform backend are advertised', () {
    const linuxChannels = <String>{
      'org.moeru.airi/anima/model/vrm',
      'org.moeru.airi/anima/model/spine',
      'org.moeru.airi/anima/model/mmd',
      'org.moeru.airi/anima/model/live2d',
    };
    final advertised = supportedModelKinds(TargetPlatform.linux);
    expect(
      advertised.toSet(),
      <ModelKind>{
        ModelKind.vrm,
        ModelKind.spine,
        ModelKind.mmd,
        ModelKind.live2d,
      },
    );

    for (final kind in advertised) {
      expect(linuxChannels, contains(runtimeFor(kind).channelName));
      expect(runtimeFor(kind).isAvailable, isTrue);
    }
  });

  test('a platform that mints the output id hands it to the stage handle', () async {
    const channelName = '${kAnimaRenderChannelPrefix}vrm-minted';
    const channel = MethodChannel(channelName);
    final minted = <int>[];
    final released = <int>[];
    var nextTexture = 100;
    final messenger = TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'load') {
        // `load` mints one id per decoded page plus one for the output
        // surface the stage paints; every id comes from the platform.
        final textureId = nextTexture;
        nextTexture += 17;
        minted.add(textureId);
        return <String, dynamic>{'handle': 'vrm-1', 'textureId': textureId};
      }
      if (call.method == 'dispose') {
        released.add(minted.removeLast());
      }
      return null;
    });
    addTearDown(() {
      messenger.setMockMethodCallHandler(channel, null);
      channel.setMethodCallHandler(null);
    });

    final backend = MethodChannelModelBackend(
      ModelKind.vrm,
      channelName,
      channel: channel,
    );
    const asset = ResolvedModelAsset(
      path: '/models/AvatarSample_A.vrm',
      source: 'file',
      originalValue: '/models/AvatarSample_A.vrm',
      fingerprint: 'synthetic',
      byteLength: 1,
    );
    final handle = await backend.load(asset);
    expect(minted, <int>[100]);
    expect(handle.textureId, 100);
    await backend.dispose(handle);
    expect(minted, isEmpty);
    expect(released, <int>[100]);
  });

  test('platform onLoadProgress calls reach the backend loadProgress stream', () async {
    const channelName = '${kAnimaRenderChannelPrefix}vrm';
    final backend = MethodChannelModelBackend(
      ModelKind.vrm,
      channelName,
      channel: const MethodChannel(channelName),
    );
    final events = <ModelLoadProgress>[];
    final sub = backend.loadProgress.listen(events.add);
    addTearDown(sub.cancel);

    final messenger =
        TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
    await messenger.handlePlatformMessage(
      channelName,
      const StandardMethodCodec().encodeMethodCall(
        const MethodCall('onLoadProgress', <String, dynamic>{
          'path': '/models/AvatarSample_A.vrm',
          'stage': 'texture',
          'detail': '512x1024',
        }),
      ),
      (_) {},
    );
    await Future<void>.delayed(Duration.zero);

    expect(events, hasLength(1));
    expect(events.single.label, 'AvatarSample_A.vrm · texture 512x1024');
  });

  test('backend load rejects a platform reply with no usable handle', () async {
    const channelName = '${kAnimaRenderChannelPrefix}vrm-invalid-handle';
    const channel = MethodChannel(channelName);
    final messenger =
        TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
    addTearDown(() async {
      messenger.setMockMethodCallHandler(channel, null);
      channel.setMethodCallHandler(null);
    });

    const asset = ResolvedModelAsset(
      path: '/models/AvatarSample_A.vrm',
      source: 'file',
      originalValue: '/models/AvatarSample_A.vrm',
      fingerprint: 'synthetic',
      byteLength: 1,
    );
    final backend = MethodChannelModelBackend(
      ModelKind.vrm,
      channelName,
      channel: channel,
    );

    for (final reply in <Object?>[
      <String, dynamic>{'textureId': 7},
      <String, dynamic>{'handle': '', 'textureId': 7},
      <String, dynamic>{'handle': 7, 'textureId': 7},
    ]) {
      messenger.setMockMethodCallHandler(
        channel,
        (call) async => reply,
      );
      await expectLater(
        backend.load(asset),
        throwsA(
          isA<ModelBackendException>()
              .having((e) => e.code, 'code', 'invalid-handle'),
        ),
      );
    }

    // A missing, malformed, or sentinel texture id is a failed load: the
    // native contract always mints an output texture, so there is no
    // legitimate null-texture handle to hand the stage.
    for (final reply in <Object?>[
      <String, dynamic>{'handle': 'vrm-1'},
      <String, dynamic>{'handle': 'vrm-1', 'textureId': null},
      <String, dynamic>{'handle': 'vrm-1', 'textureId': '7'},
      <String, dynamic>{
        'handle': 'vrm-1',
        'textureId': kAnimaRenderNoTexture,
      },
    ]) {
      messenger.setMockMethodCallHandler(
        channel,
        (call) async => reply,
      );
      await expectLater(
        backend.load(asset),
        throwsA(
          isA<ModelBackendException>()
              .having((e) => e.code, 'code', 'invalid-texture'),
        ),
      );
    }
  });
}