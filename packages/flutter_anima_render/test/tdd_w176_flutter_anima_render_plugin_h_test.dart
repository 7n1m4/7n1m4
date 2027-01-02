// SPDX-License-Identifier: MIT

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';

/// Test double for the Linux plugin half (flutter_anima_render_plugin.cc):
/// one channel per kind, validating exactly as `method_call_cb` does and
/// answering with the same codes/messages the native side sends via
/// `respond_error` / `respond_success`.
class _FakeNative {
  _FakeNative(this.channelName);

  final String channelName;
  final List<MethodCall> calls = <MethodCall>[];
  Object? Function(MethodCall call)? onCall;

  Future<Object?> handle(MethodCall call) async {
    calls.add(call);
    final custom = onCall;
    if (custom != null) return custom(call);
    final args = (call.arguments as Map?)?.cast<dynamic, dynamic>() ?? const {};
    switch (call.method) {
      case 'isAvailable':
        return true;
      case 'load':
        final path = args['path'];
        if (path is! String || path.isEmpty) {
          throw PlatformException(
            code: 'invalid-argument',
            message: 'load requires a path',
          );
        }
        return <String, dynamic>{'handle': '42', 'textureId': 7};
      case 'setOptions':
      case 'setLipSync':
      case 'setEmotion':
      case 'setAmbientPhase':
      case 'dispose':
        final handle = args['handle'];
        if (handle is! String || handle.isEmpty || handle == '0') {
          throw PlatformException(
            code: 'invalid-handle',
            message: 'missing or malformed model handle',
          );
        }
        if (handle != '42') {
          throw PlatformException(
            code: 'invalid-handle',
            message: 'unknown model handle',
          );
        }
        return null;
      default:
        throw PlatformException(
          code: 'not-implemented',
          message: 'unknown method',
        );
    }
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const kinds = <String>['vrm'];

  _FakeNative install(String kind) {
    final fake = _FakeNative('$kAnimaRenderChannelPrefix$kind');
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(MethodChannel(fake.channelName), fake.handle);
    addTearDown(() {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(MethodChannel(fake.channelName), null);
    });
    return fake;
  }

  test('channel names are exactly org.moeru.airi/anima/model/<kind>', () async {
    // The registrar in the .cc hard-codes only the VRM channel; a retired
    // kind or any other name must never receive the call.
    expect(kAnimaRenderChannelPrefix, 'org.moeru.airi/anima/model/');
    for (final kind in kinds) {
      final fake = install(kind);
      final channel = MethodChannel('$kAnimaRenderChannelPrefix$kind');
      await channel.invokeMethod<dynamic>('isAvailable');
      expect(fake.calls, hasLength(1));
      expect(fake.calls.single.method, 'isAvailable');
      expect(fake.calls.single.arguments, isNull);
      for (final retired in <String>['spine', 'mmd', 'live2d']) {
        final wrong = MethodChannel('$kAnimaRenderChannelPrefix$retired');
        await expectLater(
          wrong.invokeMethod<dynamic>('isAvailable'),
          throwsA(isA<MissingPluginException>()),
        );
        expect(wrong.name, isNot(fake.channelName));
      }
      await expectLater(
        const MethodChannel('org.moeru.airi/anima/model/nope')
            .invokeMethod<dynamic>('isAvailable'),
        throwsA(isA<MissingPluginException>()),
      );
    }
  });

  test('load sends path/source/optionsJson/maxFps and parses reply', () async {
    final fake = install('vrm');
    const channel = MethodChannel('org.moeru.airi/anima/model/vrm');
    final reply = await channel.invokeMapMethod<dynamic, dynamic>('load', {
      'path': '/models/a.vrm',
      'source': 'pack://models',
      'optionsJson': '{"maxFps":60}',
      'maxFps': 60,
    });
    expect(fake.calls.single.method, 'load');
    expect(fake.calls.single.arguments, {
      'path': '/models/a.vrm',
      'source': 'pack://models',
      'optionsJson': '{"maxFps":60}',
      'maxFps': 60,
    });
    expect(reply, {'handle': '42', 'textureId': 7});
    expect(reply!['textureId'], isNot(kAnimaRenderNoTexture));
  });

  test('load reply carrying the no-texture sentinel is detectable', () async {
    final fake = install('vrm');
    fake.onCall = (call) => <String, dynamic>{
      'handle': '9',
      'textureId': kAnimaRenderNoTexture,
    };
    const channel = MethodChannel('org.moeru.airi/anima/model/vrm');
    final reply = await channel.invokeMapMethod<dynamic, dynamic>('load', {
      'path': '/models/a.vrm',
      'source': 'pack://models',
    });
    expect(reply!['textureId'], 4294967295);
    expect(reply['textureId'], kAnimaRenderNoTexture);
    expect(reply['textureId'], 0xFFFFFFFF);
  });

  test(
    'load without path propagates invalid-argument PlatformException',
    () async {
      install('vrm');
      const channel = MethodChannel('org.moeru.airi/anima/model/vrm');
      await expectLater(
        channel.invokeMapMethod<dynamic, dynamic>('load', {
          'source': 'pack://models',
        }),
        throwsA(
          isA<PlatformException>()
              .having((e) => e.code, 'code', 'invalid-argument')
              .having((e) => e.message, 'message', 'load requires a path'),
        ),
      );
      await expectLater(
        channel.invokeMapMethod<dynamic, dynamic>('load', {
          'path': '',
          'source': 'pack://models',
        }),
        throwsA(
          isA<PlatformException>().having(
            (e) => e.code,
            'code',
            'invalid-argument',
          ),
        ),
      );
    },
  );

  test('handle methods send exact arg shapes to the right channel', () async {
    final fake = install('vrm');
    const channel = MethodChannel('org.moeru.airi/anima/model/vrm');

    await channel.invokeMethod<void>('setLipSync', {
      'handle': '42',
      'weight': 0.5,
    });
    await channel.invokeMethod<void>('setEmotion', {
      'handle': '42',
      'tag': 'happy',
      'kind': 'expression',
      'intensity': 0.75,
      'seq': 3,
      'tsMs': 123456,
    });
    await channel.invokeMethod<void>('setAmbientPhase', {
      'handle': '42',
      'phase': 1.25,
    });
    await channel.invokeMethod<void>('setOptions', {
      'handle': '42',
      'optionsJson': '{"outline":true}',
      'maxFps': 30,
    });
    await channel.invokeMethod<void>('dispose', {'handle': '42'});

    expect(fake.calls.map((c) => c.method), [
      'setLipSync',
      'setEmotion',
      'setAmbientPhase',
      'setOptions',
      'dispose',
    ]);
    expect(fake.calls[0].arguments, {'handle': '42', 'weight': 0.5});
    expect(fake.calls[1].arguments, {
      'handle': '42',
      'tag': 'happy',
      'kind': 'expression',
      'intensity': 0.75,
      'seq': 3,
      'tsMs': 123456,
    });
    expect(fake.calls[2].arguments, {'handle': '42', 'phase': 1.25});
    expect(fake.calls[3].arguments, {
      'handle': '42',
      'optionsJson': '{"outline":true}',
      'maxFps': 30,
    });
    expect(fake.calls[4].arguments, {'handle': '42'});
  });

  test('missing/malformed/unknown handle propagates invalid-handle', () async {
    install('vrm');
    const channel = MethodChannel('org.moeru.airi/anima/model/vrm');
    for (final args in <Map<String, dynamic>>[
      {'weight': 0.5},
      {'handle': '', 'weight': 0.5},
      {'handle': '0', 'weight': 0.5},
    ]) {
      await expectLater(
        channel.invokeMethod<void>('setLipSync', args),
        throwsA(
          isA<PlatformException>()
              .having((e) => e.code, 'code', 'invalid-handle')
              .having(
                (e) => e.message,
                'message',
                'missing or malformed model handle',
              ),
        ),
      );
    }
    await expectLater(
      channel.invokeMethod<void>('dispose', {'handle': '999'}),
      throwsA(
        isA<PlatformException>()
            .having((e) => e.code, 'code', 'invalid-handle')
            .having((e) => e.message, 'message', 'unknown model handle'),
      ),
    );
  });

  test(
    'unknown method propagates not-implemented; isAvailable returns bool',
    () async {
      install('vrm');
      const channel = MethodChannel('org.moeru.airi/anima/model/vrm');
      expect(await channel.invokeMethod<bool>('isAvailable'), isTrue);
      await expectLater(
        channel.invokeMethod<void>('bogusMethod', {'handle': '42'}),
        throwsA(
          isA<PlatformException>()
              .having((e) => e.code, 'code', 'not-implemented')
              .having((e) => e.message, 'message', 'unknown method'),
        ),
      );
    },
  );

  test(
    'native load failure fields survive intact (load-failed code)',
    () async {
      final fake = install('vrm');
      fake.onCall = (call) => throw PlatformException(
        code: 'load-failed',
        message: 'airi_render_load failed',
      );
      const channel = MethodChannel('org.moeru.airi/anima/model/vrm');
      await expectLater(
        channel.invokeMapMethod<dynamic, dynamic>('load', {
          'path': '/models/a.vrm',
          'source': 'pack://models',
        }),
        throwsA(
          isA<PlatformException>()
              .having((e) => e.code, 'code', 'load-failed')
              .having((e) => e.message, 'message', 'airi_render_load failed'),
        ),
      );
    },
  );
}
