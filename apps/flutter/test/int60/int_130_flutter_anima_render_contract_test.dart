// SPDX-License-Identifier: MIT

// INT-130: Integration tests for the frozen native render contract published
// by `package:flutter_anima_render` (channel prefix + no-texture sentinel) and
// exercised end-to-end through the production method-channel client
// `MethodChannelModelBackend`. Every case installs a mock platform handler on
// `TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger`, so the
// outgoing method name, argument map (including options serialization and
// motion clamping), platform-initiated cue dispatch, and typed error surfaces
// are asserted without any native renderer.

import 'dart:async';
import 'dart:convert';

import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/speech/viseme_analyzer.dart';
import 'package:anima_control/ui/model_stage.dart';
import 'package:flutter/services.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';
import 'package:flutter_test/flutter_test.dart';

const ResolvedModelAsset _asset = ResolvedModelAsset(
  path: '/models/int130.vrm',
  source: 'file',
  originalValue: '/models/int130.vrm',
  fingerprint: 'int130',
  byteLength: 7,
);

const StageExpressionCue _cue = StageExpressionCue(
  tag: 'happy',
  kind: 'expression',
  intensity: 0.75,
  actorId: 'airi',
  seq: 41,
  tsMs: 1734358800000,
);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  final calls = <MethodCall>[];
  final channels = <MethodChannel>[];

  MethodChannelModelBackend backendFor(
    String kind,
    Future<dynamic> Function(MethodCall call) responder, {
    ModelKind? backendKind,
  }) {
    final channelName = '$kAnimaRenderChannelPrefix$kind';
    final channel = MethodChannel(channelName);
    channels.add(channel);
    messenger.setMockMethodCallHandler(channel, (MethodCall call) async {
      calls.add(call);
      return responder(call);
    });
    return MethodChannelModelBackend(
      backendKind ?? ModelKind.vrm,
      channelName,
      channel: channel,
    );
  }

  tearDown(() {
    for (final channel in channels) {
      messenger.setMockMethodCallHandler(channel, null);
      channel.setMethodCallHandler(null);
    }
    channels.clear();
    calls.clear();
  });

  group('package constants', () {
    test('the barrel publishes the frozen prefix and UINT32_MAX sentinel', () {
      expect(
        kAnimaRenderChannelPrefix,
        'org.moeru.airi/anima/model/',
        reason: 'the frozen channel prefix is shared by app and native host',
      );
      expect(
        kAnimaRenderNoTexture,
        0xFFFFFFFF,
        reason: 'AIRI_RENDER_NO_TEXTURE is the native no-texture sentinel',
      );
      expect(kAnimaRenderNoTexture, 4294967295);
    });

    test('the channel name for the VRM kind is prefix + kind', () {
      for (final kind in <String>['vrm']) {
        final channelName = '$kAnimaRenderChannelPrefix$kind';
        expect(
          channelName,
          'org.moeru.airi/anima/model/$kind',
          reason: 'the frozen channel contract must not drift',
        );
      }
    });
  });

  group('method-channel calls and options serialization', () {
    test('load serializes path, source and JSON-encoded options', () async {
      final backend = backendFor('vrm', (call) async {
        return <String, dynamic>{'handle': 'h-int130', 'textureId': 42};
      });

      final handle = await backend.load(
        _asset,
        options: <String, dynamic>{'lod': 2, 'maxFps': 60},
      );

      expect(handle.id, 'h-int130');
      expect(handle.textureId, 42);
      expect(calls, hasLength(1));
      expect(calls.single.method, 'load');
      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args['path'], '/models/int130.vrm');
      expect(args['source'], 'file');
      expect(jsonDecode(args['optionsJson'] as String), <String, dynamic>{
        'lod': 2,
        'maxFps': 60,
      });
      expect(args['maxFps'], 60);
    });

    test('load without options omits optionsJson entirely', () async {
      final backend = backendFor('vrm', (call) async {
        return <String, dynamic>{'handle': 'h-int130', 'textureId': 42};
      });

      await backend.load(_asset);

      expect(calls.single.method, 'load');
      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args.containsKey('optionsJson'), isFalse);
      expect(args.containsKey('maxFps'), isFalse);
    });

    test(
      'playMotion serializes loop as -1/1/0 and clamps motion options',
      () async {
        final backend = backendFor('vrm', (call) async => null);

        await backend.playMotion(
          const NativeModelHandle('h-int130', textureId: 42),
          'wave',
        );
        await backend.playMotion(
          const NativeModelHandle('h-int130', textureId: 42),
          'wave',
          loop: true,
          crossfadeSeconds: 0.25,
          timeScale: 1.5,
        );
        await backend.playMotion(
          const NativeModelHandle('h-int130', textureId: 42),
          'wave',
          loop: false,
        );

        expect(calls.map((call) => call.method), List.filled(3, 'playMotion'));
        final first = calls[0].arguments as Map<dynamic, dynamic>;
        expect(first['handle'], 'h-int130');
        expect(first['name'], 'wave');
        expect(first['loopMode'], -1, reason: 'no loop argument stays -1');
        expect(first['crossfadeSeconds'], 0.5, reason: 'default crossfade');
        expect(first['timeScale'], 1.0);
        final looping = calls[1].arguments as Map<dynamic, dynamic>;
        expect(looping['loopMode'], 1);
        expect(looping['crossfadeSeconds'], 0.25);
        expect(looping['timeScale'], 1.5);
        final stopped = calls[2].arguments as Map<dynamic, dynamic>;
        expect(stopped['loopMode'], 0);
      },
    );

    test(
      'playMotion clamps crossfade and timeScale to their ceilings',
      () async {
        final backend = backendFor('vrm', (call) async => null);

        await backend.playMotion(
          const NativeModelHandle('h-int130', textureId: 42),
          'wave',
          crossfadeSeconds: 999,
          timeScale: 999,
        );

        final args = calls.single.arguments as Map<dynamic, dynamic>;
        expect(args['crossfadeSeconds'], 60, reason: 'crossfade ceiling');
        expect(args['timeScale'], 100, reason: 'timeScale ceiling');
      },
    );

    test('setOptions serializes options and extracts maxFps for the native '
        'rate limiter', () async {
      final backend = backendFor(
        'vrm',
        (call) async => null,
        backendKind: ModelKind.vrm,
      );

      await backend.setOptions(
        const NativeModelHandle('h-int130', textureId: 42),
        <String, dynamic>{'maxFps': 30, 'idle': true},
      );

      expect(calls.single.method, 'setOptions');
      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args['handle'], 'h-int130');
      expect(jsonDecode(args['optionsJson'] as String), <String, dynamic>{
        'maxFps': 30,
        'idle': true,
      });
      expect(args['maxFps'], 30);
    });

    test('setOptions omits maxFps when no fps key is present', () async {
      final backend = backendFor(
        'vrm',
        (call) async => null,
        backendKind: ModelKind.vrm,
      );

      await backend.setOptions(
        const NativeModelHandle('h-int130', textureId: 42),
        <String, dynamic>{'skin': 'default'},
      );

      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args.containsKey('maxFps'), isFalse);
    });
  });

  group('cue dispatch', () {
    test('setEmotion forwards the full cue envelope to the channel', () async {
      final backend = backendFor('vrm', (call) async => null);

      await backend.setEmotion(
        const NativeModelHandle('h-int130', textureId: 42),
        _cue,
      );

      expect(calls.single.method, 'setEmotion');
      expect(calls.single.arguments, <String, dynamic>{
        'handle': 'h-int130',
        'tag': 'happy',
        'kind': 'expression',
        'intensity': 0.75,
        'seq': 41,
        'tsMs': 1734358800000,
      });
    });

    test('setLipSync forwards the handle and weight', () async {
      final backend = backendFor('vrm', (call) async => null);

      await backend.setLipSync(
        const NativeModelHandle('h-int130', textureId: 42),
        0.4,
      );

      expect(calls.single.method, 'setLipSync');
      expect(calls.single.arguments, <String, dynamic>{
        'handle': 'h-int130',
        'weight': 0.4,
      });
    });

    test('setVisemes spreads the viseme map and falls back to setLipSync '
        'on an unimplemented platform method', () async {
      final backend = backendFor('vrm', (call) async {
        if (call.method == 'setVisemes') {
          throw PlatformException(code: 'not-implemented');
        }
        return null;
      });

      await backend.setVisemes(
        const NativeModelHandle('h-int130', textureId: 42),
        VisemeWeights(aa: 0.8, oh: 0.3),
      );

      expect(calls.map((call) => call.method), <String>[
        'setVisemes',
        'setLipSync',
      ]);
      final visemeArgs = calls.first.arguments as Map<dynamic, dynamic>;
      expect(visemeArgs['handle'], 'h-int130');
      expect(visemeArgs['aa'], 0.8);
      expect(visemeArgs['ih'], 0.0);
      expect(visemeArgs['ou'], 0.0);
      expect(visemeArgs['ee'], 0.0);
      expect(visemeArgs['oh'], 0.3);
      final fallback = calls.last.arguments as Map<dynamic, dynamic>;
      expect(fallback['handle'], 'h-int130');
      expect(fallback['weight'], 0.8, reason: 'fallback uses maxWeight');
    });

    test('a platform-initiated onLoadProgress is dispatched to the load '
        'progress stream', () async {
      final backend = backendFor('vrm', (call) async => null);

      final events = <ModelLoadProgress>[];
      final subscription = backend.loadProgress.listen(events.add);
      final received = Completer<void>();
      backend.loadProgress.listen((_) {
        if (!received.isCompleted) received.complete();
      });

      ByteData? reply;
      await messenger.handlePlatformMessage(
        backend.channelName,
        const StandardMethodCodec().encodeMethodCall(
          const MethodCall('onLoadProgress', <String, dynamic>{
            'path': '/models/int130.vrm',
            'stage': 'texture',
            'detail': '512x1024',
          }),
        ),
        (ByteData? data) => reply = data,
      );
      await pumpEventQueue();

      expect(reply, isNotNull, reason: 'the handler must answer the platform');
      await received.future.timeout(const Duration(seconds: 5));
      await subscription.cancel();
      expect(events, hasLength(1));
      expect(events.single.path, '/models/int130.vrm');
      expect(events.single.stage, 'texture');
      expect(events.single.detail, '512x1024');
    });
  });

  group('error surfaces', () {
    test(
      'a non-positive or sentinel textureId fails the load loudly',
      () async {
        final backend = backendFor('vrm', (call) async {
          return <String, dynamic>{'handle': 'h-int130', 'textureId': 0};
        });

        await expectLater(
          backend.load(_asset),
          throwsA(
            isA<ModelBackendException>().having(
              (error) => error.code,
              'code',
              'invalid-texture',
            ),
          ),
        );
      },
    );

    test('an empty handle fails the load with invalid-handle', () async {
      final backend = backendFor('vrm', (call) async {
        return <String, dynamic>{'handle': '', 'textureId': 42};
      });

      await expectLater(
        backend.load(_asset),
        throwsA(
          isA<ModelBackendException>().having(
            (error) => error.code,
            'code',
            'invalid-handle',
          ),
        ),
      );
    });

    test(
      'a PlatformException is surfaced as a typed ModelBackendException',
      () async {
        final backend = backendFor('vrm', (call) async {
          throw PlatformException(
            code: 'decode-failed',
            message: 'VRM parse error',
          );
        });

        await expectLater(
          backend.load(_asset),
          throwsA(
            isA<ModelBackendException>()
                .having((error) => error.code, 'code', 'decode-failed')
                .having((error) => error.message, 'message', 'VRM parse error'),
          ),
        );
      },
    );

    test('dispose is idempotent: invalid-handle is swallowed, other codes '
        'surface', () async {
      final backend = backendFor('vrm', (call) async {
        throw PlatformException(code: 'invalid-handle');
      });

      await backend.dispose(const NativeModelHandle('h-int130', textureId: 42));
      expect(calls.single.method, 'dispose');

      final failing = backendFor('vrm', (call) async {
        throw PlatformException(code: 'gpu-lost', message: 'context lost');
      });
      await expectLater(
        failing.dispose(const NativeModelHandle('h-int130', textureId: 42)),
        throwsA(
          isA<ModelBackendException>().having(
            (error) => error.code,
            'code',
            'gpu-lost',
          ),
        ),
      );
    });
  });
}
