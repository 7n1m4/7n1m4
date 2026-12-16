// SPDX-License-Identifier: MIT

// jr50: MethodChannelModelBackend motion/viseme/dispose channel contract.
// Every outgoing call is verified against a mock method channel; no native
// renderer is involved. Matches the exact API read from
// lib/features/stage/method_channel_backend.dart and lib/features/stage/model_backend.dart.

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/speech/viseme_analyzer.dart';
import 'package:anima_control/ui/model_stage.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const channelName = 'jr50/motion-backend';
  const channel = MethodChannel(channelName);
  const handle = NativeModelHandle('h-jr50', textureId: 9);
  late TestDefaultBinaryMessenger messenger;
  late List<MethodCall> calls;
  late MethodChannelModelBackend backend;

  setUp(() {
    messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    calls = [];
    backend = MethodChannelModelBackend(
      ModelKind.vrm,
      channelName,
      channel: channel,
    );
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call);
      if (call.method == 'load') {
        return <String, dynamic>{'handle': 'h-jr50', 'textureId': 9};
      }
      return null;
    });
  });

  tearDown(() {
    messenger.setMockMethodCallHandler(channel, null);
    channel.setMethodCallHandler(null);
  });

  test('1. motion option defaults and bounds clamping behave as implemented', () async {
    // VRM defaults: crossfade 0.5, timeScale 1.0, fade 0.3
    await backend.playMotion(handle, 'wave');
    expect(calls.last.arguments['crossfadeSeconds'], 0.5);
    expect(calls.last.arguments['timeScale'], 1.0);

    await backend.stopMotion(handle);
    expect(calls.last.arguments['fadeSeconds'], 0.3);

    // MMD default crossfade is 0.4 (VRM is 0.5).
    final mmd = MethodChannelModelBackend(
      ModelKind.mmd,
      channelName,
      channel: channel,
    );
    await mmd.playMotion(handle, 'wave');
    expect(calls.last.arguments['crossfadeSeconds'], 0.4);

    // Clamping: finite out-of-range values are clamped to [0, maximum].
    await backend.playMotion(handle, 'wave', crossfadeSeconds: 1000);
    expect(calls.last.arguments['crossfadeSeconds'], 60.0);
    await backend.playMotion(handle, 'wave', timeScale: -5);
    expect(calls.last.arguments['timeScale'], 0.0);
    await backend.stopMotion(handle, fadeSeconds: -1);
    expect(calls.last.arguments['fadeSeconds'], 0.0);

    // Nonfinite values fall back to the default.
    await backend.playMotion(handle, 'wave', crossfadeSeconds: double.nan);
    expect(calls.last.arguments['crossfadeSeconds'], 0.5);
    await backend.playMotion(handle, 'wave', timeScale: double.infinity);
    expect(calls.last.arguments['timeScale'], 1.0);
    await backend.stopMotion(handle, fadeSeconds: double.negativeInfinity);
    expect(calls.last.arguments['fadeSeconds'], 0.3);
  });

  test('2. loadMotion sends exact method name and argument map', () async {
    await backend.loadMotion(handle, 'dance', '/models/dance.vrma');
    expect(calls.map((c) => c.method), <String>['loadMotion']);
    expect(
      calls.last.arguments,
      <String, dynamic>{
        'handle': 'h-jr50',
        'name': 'dance',
        'assetPath': '/models/dance.vrma',
      },
    );
  });

  test('3. playMotion forwards handle, name, loop, fade/crossfade, and timeScale', () async {
    await backend.playMotion(handle, 'dance#loop');
    expect(
      calls.last.arguments,
      <String, dynamic>{
        'handle': 'h-jr50',
        'name': 'dance#loop',
        'loopMode': -1,
        'crossfadeSeconds': 0.5,
        'timeScale': 1.0,
      },
    );

    await backend.playMotion(handle, 'dance', loop: false);
    expect(calls.last.arguments['loopMode'], 0);

    await backend.playMotion(handle, 'dance', loop: true);
    expect(calls.last.arguments['loopMode'], 1);

    await backend.playMotion(handle, 'dance', crossfadeSeconds: 0.7, timeScale: 2);
    expect(
      calls.last.arguments,
      <String, dynamic>{
        'handle': 'h-jr50',
        'name': 'dance',
        'loopMode': -1,
        'crossfadeSeconds': 0.7,
        'timeScale': 2.0,
      },
    );
  });

  test('4. stopMotion forwards handle and fade argument', () async {
    await backend.stopMotion(handle);
    expect(
      calls.last.arguments,
      <String, dynamic>{'handle': 'h-jr50', 'fadeSeconds': 0.3},
    );

    await backend.stopMotion(handle, fadeSeconds: 0.7);
    expect(
      calls.last.arguments,
      <String, dynamic>{'handle': 'h-jr50', 'fadeSeconds': 0.7},
    );

    await backend.stopMotion(handle, fadeSeconds: 0);
    expect(
      calls.last.arguments,
      <String, dynamic>{'handle': 'h-jr50', 'fadeSeconds': 0.0},
    );
  });

  test('5. dispose treats PlatformException(code: invalid-handle) as idempotent success', () async {
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call);
      throw PlatformException(code: 'invalid-handle', message: 'unknown handle');
    });
    await expectLater(backend.dispose(handle), completes);
    expect(calls.last.method, 'dispose');
  });

  test('6. setVisemes sends the 5-vowel payload with exact channel keys', () async {
    final visemes = VisemeWeights(
      aa: 0.1,
      ih: 0.2,
      ou: 0.3,
      ee: 0.4,
      oh: 0.5,
    );
    await backend.setVisemes(handle, visemes);
    expect(
      calls.last.arguments,
      <String, dynamic>{
        'handle': 'h-jr50',
        'aa': 0.1,
        'ih': 0.2,
        'ou': 0.3,
        'ee': 0.4,
        'oh': 0.5,
      },
    );
  });
}
